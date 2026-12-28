# 关系快照单次物化设计（消除双副本）

## 背景

上一轮内存治理收敛（`memory-bounds-convergence-plan.md`）中，本项因属
架构级去重被列为范围外残留：同一关系快照 epoch 在进程内被物化两份，
各带独立的分片 LRU 与路由缓存。本设计给出独立任务的修改方向：
让同一 `(project_id, epoch)` 的分片基底快照在进程内只有一个所有者，
发布方、热更新构建方、查询方共享同一实例。

## 现状（证据）

物化入口：所有生产路径都经 `RelationSnapshotIndex::from_store`
（`cce-codegraph`）新建一个 `ShardedSnapshotIndex`，其内部状态相互独立：

- 分片目录 `ShardDirectory`（描述符向量；store 路径只装描述符，廉价）；
- 分片 LRU（`LruState`：`HashMap<shard_id, Arc<InMemoryRelationSnapshotIndex>>`
  + 插入序 + 估算字节账），上限由 `ShardQueryConfig` 的
  `shard_lru_shards`（默认 4）与 `shard_lru_bytes`（256 MiB 名义）控制；
- 路由缓存 `RouteCache`（九张子表 + 全量文件路径列表），上限
  `route_cache_entries`（总量切分后）。

各持一份实例的持有者：

| 持有者 | 位置 | 生命周期 |
|---|---|---|
| `RelationBaseCache`（热更新构建侧） | `cce-orchestrator/src/index/relation_base_cache.rs`，每项目一个关系处理器各一份 | 进程内随处理器常驻，`get_or_load` epoch 命中复用，delta 链上限 10 |
| `RelationRuntime` 的 `PublishedSnapshot` | `cce-server-shared/src/runtime/relation_runtime.rs`，引擎 `ProjectCache` 按项目缓存（上限 `cache.engine.max_projects`） | 查询侧常驻，随发布替换（旧 `Arc` 在在途查询结束后释放） |
| 发布器一次性加载 | `relation_publisher/publisher.rs`（全量发布 `publish`、重建准备 `prepare_rebuild`）、`compaction.rs`（压缩两次加载）、`engine/relation.rs`（冷启动恢复/重发布三处）、`engine/ops.rs`（校验一处）、`export_processor.rs`（导出一处） | 多为短时用完即弃，但发布路径加载的实例会进入 `PublishedSnapshot` 长期驻留 |

已经共享、不是问题的部分：

- 热更新 delta 发布路径已是零拷贝：处理器从 `RelationBaseCache` 取
  layered 视图经 `publish_delta(Some(view))` 传入发布方，运行时投影与
  构建侧共用同一基底 `Arc`，只是把新 delta 追加进链（`publisher.rs`
  注释亦明确此意）。冷路径（`base=None`）才另行加载基底。
- `LayeredSnapshotIndex` 本身对基底与 delta 都是 `Arc` 共享，视图克隆廉价。

真正的双副本窗口：

1. 全量索引发布后：发布方在 `publish` 中对新 epoch 执行 `from_store`
   并把该实例放进 `PublishedSnapshot`（查询侧副本 A）。随后第一次热更新，
   处理器在 `RelationBaseCache::get_or_load` 对同一 epoch 未命中，再次
   `from_store`（构建侧副本 B）。A、B 各自维护分片 LRU 与路由缓存——
   同一分片被装配成两份 `InMemoryRelationSnapshotIndex` 分别驻留，
   名义上界翻倍，实际堆量也随之约翻倍（T6 后单份已大幅瘦身，但倍数关系不变）。
2. 冷启动恢复同理：引擎恢复路径加载运行时副本 A；处理器首次热更新时
   再建副本 B；其后 delta 发布才以 B 替换运行时投影，A 随之可释放。
   即双副本存在于"全量/冷启 → 首次热更新"之间，且该窗口可达进程整个
   闲置期（无热更新时永不收敛）。
3. 附带不一致风险：两份实例的分片 LRU 淘汰互不知情，`capacity_report`
   按实例上报，运维侧看到的驻留量是单份口径，真实总量需乘以副本数。

## 设计目标

- 同一 `(project_id, epoch)` 的基底 `RelationSnapshotIndex` 在进程内
  唯一物化：发布、恢复、热更新构建、导出共用同一 `Arc`。
- delta 链只有一个权威来源（归属见方案），消除构建侧链与运行时链
  各自维护同一批 delta 的双账（当前运行时链由传入视图携带，构建侧
  缓存另存一份 `Vec<Arc<SnapshotDelta>>`，属同一批 `Arc` 的双份索引）。
- epoch 纪律不变：绝不服务过期 epoch；CAS 连续性、压缩替换、项目删除
  失效语义与现状等价；多进程他方推进 epoch 时靠 epoch 键校验自愈。
- 分层不倒置：共享组件落在 `cce-codegraph`（两端共同下层），
  `cce-orchestrator` 与 `cce-server-shared` 都可依赖，禁止反向依赖。

## 方案选项

### 方案 A（推荐）：注册表统一所有权，`cce-codegraph` 内新增快照注册表

在 `cce-codegraph` 的快照模块新增注册表类型（原模块内扩展，不新建
"新版"模块），职责等同把 `RelationBaseCache` 的 `CachedBase{
base, deltas, epoch}` 状态上提为进程级单例注册表：

- 引擎在启动时创建一个注册表实例并同时注入发布方（`cce-server-shared`）
  与关系处理器工厂（`cce-orchestrator` 的 `factory.rs` 已有
  `with_shard_config` 注入链，照此加 `with_snapshot_registry`）。
- 注册表 API 面按职责收敛为四类：按 `(project, epoch)` 取 layered 视图
  （命中复用基底、未命中经 `from_store` 物化并登记）、发布后登记
  （全量发布与压缩产生新基底时以同一 `Arc` 登记，取代自建副本）、
  追加 delta（连续性校验与链长上限沿用现行规则，超限按既有语义丢条目）、
  失效（项目删除/重置/压缩替换时整条目或单项目移除）。
- `RelationBaseCache` 退化为注册表的薄适配或删除：其 `get_or_load`、
  `update`、`rebuild_from_compacted`、`remove` 四个操作逐一映射到注册表
  对应语义，调用方（处理器状态、config_parser、publish）改持注册表句柄。
- 发布器全量路径改为：`from_store` 物化一次 → 同时登记注册表与发布到
  `RelationRuntime`（同一 `Arc`）；`prepare_rebuild` 与冷启动恢复路径
  改为向注册表取视图，不再自建实例；`publish_delta` 的 `Option<Layered>`
  参数取消，恒由注册表按 `delta.base_epoch` 取视图（冷路径与热路径合一，
  删除"冷路径自建基底"分支）。
- 注册表容量：按项目条目数上限（复用 `cache.engine.max_projects` 口径，
  由引擎注入），超限淘汰最旧项目整条目；在途 `Arc` 持有者不受影响。

优点：所有权单一、epoch 纪律集中、两处 LRU 合一后名义预算即真实预算；
改动面是"注入一个已有形态的句柄"，构建侧与发布侧 API 大体保留。
缺点：注册表需处理发布与构建的并发时序（见风险节）；`cce-codegraph`
新增一个进程级状态类型，需明确其线程语义（内部 `DashMap` + 条目级
更新，与现 `RelationBaseCache` 同构，可直接平移其实现）。

### 方案 B（过渡）：仅共享分片 LRU，目录与路由仍双份

把 `LruState` 抽为可注入的共享对象（键含 `project_id+epoch+shard_id`），
各 `ShardedSnapshotIndex` 实例共用同一份装配分片缓存；目录与路由缓存
仍按实例持有（目录廉价，路由是条目级小缓存）。

优点：改动最小，不动所有权与时序；装配分片是单份内最大的堆占用，
共享后该部分即单份。缺点：同一分片可被两实例以不同预估字节判定淘汰，
字节账需统一口径；注册表方案落地后此项自然消失，作为独立终态不彻底。
定位为方案 A 风险过高时的回退阶梯，不建议作为终态单独交付。

### 方案 C（备选）：运行时即唯一所有者，构建侧经回调取视图

删除 `RelationBaseCache`，热更新处理器通过注入的回调（定义在
`cce-orchestrator`、实现在 `cce-server-shared` 的运行时侧）取得与
运行时相同的 layered 视图。所有权概念最干净，但回调需携带
`store`、epoch 查询、delta 追加等全套语义，trait 面大于方案 A 的
句柄注入，且发布器与运行时同处 `cce-server-shared` 内部的时序
（发布先写存储再换运行时投影）本就需注册表居中协调。不推荐。

## 分阶段实施（方案 A）

1. 注册表落地（`cce-codegraph`）：平移 `RelationBaseCache` 状态与
   epoch/链长语义为注册表实现，补单测（命中同一 `Arc`、epoch 不连续
   丢弃、链满丢弃、压缩替换、项目失效）。此阶段不接线，行为零变化。
2. 基底单例化：发布方全量发布、冷启动恢复、`prepare_rebuild`、导出、
   校验五处加载点改为经注册表登记/获取，同一 epoch 只物化一次；
   构建侧 `RelationBaseCache` 改为委托注册表取基底（delta 链暂仍自持）。
   验收点：四处取到的基底 `Arc` 指针相等（单测以 `Arc::ptr_eq` 锁定）。
3. delta 链归一：注册表接管链的追加与上限，发布器 `publish_delta`
   删除 `Option` 分支与冷路径自建基底，恒向注册表取视图；
   `RelationBaseCache` 删除（状态机无双写）。压缩走注册表替换基底接口。
4. 容量与淘汰：注册表按项目上限淘汰整条目；`capacity_report` 改为
   按注册表汇总（同一项目的 loaded/bytes 只报一份）。

## 风险与纪律

- 并发时序：发布方激活新 epoch 与构建方按旧 epoch 构建可并发存在
  （既有 CAS 已防静默覆盖）。注册表只缓存"已激活 epoch 的基底"，
  取视图时 epoch 不匹配即按既有规则丢条目冷加载，不得自动跟随新 epoch。
- 压缩替换瞬间：旧基底被在途查询持有时不释放内存直至引用归零，
  注册表替换只换登记，不强摘在途 `Arc`（与现状 `Arc` 语义一致）。
- 跨进程：另一进程推进 epoch 后，本进程注册表条目在下次按新 epoch
  取视图时判过期并重建，行为与现 `get_or_load` 等值校验一致。
- 回退：阶段 2 前注册表未接线，回退成本为零；阶段 3 后删除了旧缓存
  类型，如需回退只能整阶回滚提交，不保留双轨开关（项目无兼容方针）。

## 涉及文件（预估）

- `crates/parser/cce-codegraph/src/index/snapshot_index.rs` 及
  `snapshot_index/` 子模块：注册表类型、分片基底登记入口。
- `crates/app/cce-orchestrator/src/index/relation_base_cache.rs`（删除或瘦身）、
  `hot_update/processors/relation/**`（状态、config_parser、publish、factory）。
- `crates/app/cce-server-shared/src/runtime/relation_publisher/**`
  （publisher、compaction）、`runtime/relation_runtime.rs`（接口不变）、
  `engine/relation.rs`、`engine/ops.rs`、`engine.rs`（构造并注入注册表）。

## 验收标准

- 同 epoch 基底单例：发布、恢复、热更新构建、导出四路径取到的基底
  `Arc::ptr_eq` 为真；不同 epoch 不串用。
- 驻留收敛：`capacity_report` 按项目只计一份 LRU；library 档全量发布后
  至首次热更新窗口内，两份实例消失，阶段 RSS（`rss_file_kb` 与匿名堆）
  差值与一份分片 LRU 占用同量级。
- 语义不变：发布器、运行时、base cache 既有测试全过；delta 链上限、
  epoch 冲突、压缩替换的既有行为逐项有测锁定。
- 无跨层依赖新增：注册表只依赖 `cce-types` 的 store 契约与
  `ShardQueryConfig`；`cargo_check`/clippy 全目标通过。

## 评审结论与修正方向（已落地）

方案 A 成立，方案 B 不作为终态（目录与路由仍双份只是推迟问题），
方案 C 不采用（回调面大于句柄注入，且发布时序本就需要居中所有者）。
评审发现原文三处关键不精确，落地时已修正：

1. epoch 有两个概念，不能用单一 `(project, epoch)` 键表达全部状态。
   分片基底的身份是 `base_epoch`，逻辑代际是尾部 epoch（基底加已发布
   delta 链）。注册表条目按项目持有 `{base_epoch, tail_epoch, base,
   deltas}`，与旧基底缓存同构；按尾部 epoch 取视图时若基底 epoch 未变
   只刷新链、不重新物化基底。
2. 原文遗漏一个既有正确性缺陷：从尾部 epoch 直接 `from_store` 只得到
   基底分片视图（`from_store` 内部解析到基底 epoch 后丢弃 delta），旧
   基底缓存冷加载、引擎恢复与运行时刷新都曾把这份基底视图当作尾部
   代际使用。注册表冷加载必须解析基底 epoch 并重放持久化 delta 链；
   发布器冷路径的 `find_base_epoch + get_delta_chain` 手工拼装随之删除，
   冷启动恢复对 delta 代际改为按基底校验、按尾部视图服务。
3. shard 配置不能由注册表单方持有：发布方用引擎全局配置、热更新构建方
   用项目配置，两者可能不同。注册表不存配置，各调用方在冷加载时传入，
   首次物化决定该基底的预算；`set_relation_config` 不再整体替换缓存
   （旧实现每次设置都丢弃缓存），只更新构建方传入的配置。

其余落地决策：`publish_delta` 的 `Option<Layered>` 参数删除（trait、
发布器与全部测试替身同步收敛），发布方在激活成功后向注册表追加 delta
作为唯一写方，构建方不再自行更新链；未激活的发布候选不登记、不追加。
注册表容量与引擎 `cache.engine.max_projects` 同源，运行时移除与全量
缓存清理同步失效注册表条目；项目级条目锁保证同一项目并发冷加载只
物化一次（旧缓存的 `get_or_load` 无单航班，并发未命中可能双物化）。
`capacity_report` 此前没有生产汇总路径，只有单实例报告，本次新增注册表
按项目汇总的报告，最终验收口径为每项目一份。
