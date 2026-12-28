# 内存上界收敛改造清单与方案

## 背景

项目没有进程级硬内存上限（无 cgroup 自动探测、无 `RLIMIT_AS`、无替代分配器），
内存治理由批处理流控、缓存容量、存储配额与批间隙回收组合承担。本轮审计的
结论是：骨架（字节波次、队列强制提交、分片 LRU、governor 降并发）已成立，
但多处名义上限与实际占用不一致、多处按条目而非字节计量、若干旋钮空转
或被硬编码绕过。本清单逐项给出修改方向、期望结果与验收方式，按编号顺序实施。

原则（沿用既有约定）：参与正确性的数据不做静默淘汰；无向后兼容包袱，
直接修改原模块；配置项名保持其职责语义，不新增版本化模块。

## 任务清单

### T1 默认文件处理并发封顶

- 现状：`BatchConfig::default_file_concurrency()` 返回逻辑 CPU 数且无上限，
  作为 `process_concurrency` 默认值，64 核机器即 64 个在途文件，
  峰值 ≈ 并发 × 单文件膨胀（源字节:驻留约 1:24～1:60）。`balanced_project`
  已有 12 的封顶样例，但默认配置未采用；热更新并行解析同样无封顶。
- 修改方向：抽出单一封顶常量（12），`BatchConfig::default()` 与
  `balanced_project` 共用；`high_throughput_project` 保持 24 上限不变。
  `IndexOptions::default()` 与热更新 `process_files_parallel` 改走封顶值。
- 期望结果：任意主机上默认在途文件数 ≤ 12；显式配置仍可任意调大；
  批峰值不再随核数线性抬高。

### T2 删除空转配置 `parse_concurrency`

- 现状：`[orchestrator.batch].parse_concurrency` 在全仓无消费方
  （索引路径只用 `process_concurrency` 信号量；热更新用硬编码 8），
  是误导性旋钮。
- 修改方向：从 `BatchConfig`、`ProjectBatchPatch`、合并逻辑、校验与各预设中删除；
  同步删除示例配置中的相关注释（若有）。
- 期望结果：配置面与生效面一一对应，用户调大该值不再误以为生效。

### T3 分块缓存改字节双限并修正禁用语义

- 现状：`cache.chunk.max_entries`（100 条）是唯一上限，单条值是整文件
  双路 chunk 向量，字节量无界；`cache.enabled=false` 时引擎传 0，
  而构造器 `max(1)` 仍保留 1 条，"禁用"不彻底。
- 修改方向：`ChunkCacheConfig` 新增 `max_bytes`（默认 32 MiB）；
  缓存本体改为同时维护条目 LRU 与字节账（写入时按 chunk 文本与元数据
  估算字节、替换扣旧、超限淘汰最旧、超过字节预算的单条不入缓存）；
  容量 0 表示禁用（不读不写）。引擎构建器新增统一注入入口
  `with_chunk_cache_limits(entries, bytes)`，旧 `with_chunk_cache_size`
  保留为仅设条目的薄封装（字节取默认）。
- 期望结果：分块缓存的常驻字节有确定性上界；关闭缓存后零条目驻留；
  条目命中行为不变（同键同源仍命中）。

### T4 查询结果缓存补字节权重双限

- 现状：`query_result` 的 moka 缓存只按条目数（1000/项目）计量，
  单条结果含全文片段，字节量无界，且每项目一份、与引擎项目数叠加。
- 修改方向：`QueryResultCacheConfig` 新增 `max_bytes`（默认 64 MiB）；
  `CacheConfig` 透传；moka 使用 weigher，单条权重取
  `max(估算字节, max_bytes/max_entries)`，使总权重上限同时蕴含
  条目数与字节数双限；`max_bytes=0` 回退为仅条目限。
- 期望结果：每项目查询结果缓存 ≤ 64 MiB 且 ≤ 1000 条（二者取严）；
  命中语义（键含 epoch 视图）不变。

### T5 分片字节计价纠偏与路由缓存倍数修正

- 现状：`[relation.shard].shard_lru_bytes` 按落盘行数固定系数估算
  （实体 512B、关系 640B），远低于含克隆边与派生索引的实际堆量；
  `route_cache_entries` 名义 4096，实际是 9 个 LRU 各 4096。
- 修改方向：`RelationShardDescriptor::estimated_bytes` 系数提高到堆量级
  （文件 1024B、实体 2048B、关系 1024B、依赖 256B）；`RouteCache`
  改为总量切分（每子缓存 = 总量/9，至少 1），使配置值即真实总量。
- 期望结果：256 MiB 分片 LRU 预算对应的实际堆量收敛到同量级；
  路由缓存实际条目数与配置一致。

### T6 关系快照派生结构去重（传递闭包按需、边索引不克隆）

- 现状：每个装配的分片都预计算全体文件的双向传递闭包
  （`TransitiveFileDeps::propagate`，O(文件数×闭包)）与
  `QueryOptimizedIndex` 对全部边的克隆（`callees_by_caller`），
  与 `resolved_relation_index`、`reverse_callee_index` 重复表示同一批边；
  而分片查询路径已有按需传递走查（`transitive_walk`）。
- 修改方向：`TransitiveFileDeps` 只存直接邻接，`transitive_*_of` 改为
  查询时按既有深度语义 BFS 展开（不再物化闭包）；`QueryOptimizedIndex`
  不再克隆边向量（`callees_by_caller` 留空），`relations_of` 回落到
  `resolved_relation_index` 现成回退路径；`callers_by_callee`
  （纯整型派生）保持。公开类型与方法签名不变，语义（排序、深度）不变。
- 期望结果：分片装配的实际堆量显著下降且与 T5 的计价对齐；
  传递依赖查询结果与改造前逐项一致；单次查询成本仍为有界 BFS。

### T7 `RelationBaseCache` delta 链上限

- 现状：该缓存按项目实例化（每项目一个处理器），项目数无界问题不存在；
  但发布 delta 链只靠服务端压缩回收，压缩失败或未触发时链无界增长。
- 修改方向：`update` 追加 delta 前检查链长上限（10，与压缩
  `max_chain_length` 对齐）；超限丢弃缓存条目，下次 `get_or_load` 从
  存储冷加载（语义等价于既有 epoch 不连续丢弃路径）。
- 期望结果：delta 链常驻有确定性上界；超限走冷加载而非错误结果。

### T8 回收动作统一与回收点扩展

- 现状：RSS 采样与优先级（governor 优先于条件 trim、每间隙至多回收一次）
  只写在全量索引批间隙一处；热更新并行波次、无终局后均无回收点。
- 修改方向：在 `cce-utils` 抽出单一 helper（采样一次、同一优先级、
  返回动作枚举），批间隙改用之（行为与计数不变）；全量索引在关系终局后
  与收尾处各补一次同规则回收；热更新 `FileProcessor` 按波次调用 helper
  （阈值默认取 `BatchConfig` 主机推导默认，并提供构建器注入点）。
- 期望结果：回收逻辑一份实现、两处计数口径一致；热更新与长跑终局后
  不再长期攥住 arena 滞留；非 Linux 平台仍为 no-op。

### T9 工作集缓存记账修正（单条超限与同键替换）

- 现状：`BuildSymbolView` 的 `SizedCache` 与 `LocalSymbolStore` 在单条
  超过字节预算时先淘汰全部再强行插入，预算被单条击穿；同键替换时
  字节账不扣旧值（高估淘汰）。
- 修改方向：单条估算字节超过预算时直接不缓存（返回值不受影响）；
  写入前若同键已存在先扣旧字节再按新值计。
- 期望结果：工作集字节永远不超过配置预算（装得下才驻留）；
  反复同键写入不再虚增占用导致无效淘汰。

### T10 默认开启指标淘汰并给"0=不限"设校验上限

- 现状：`metrics.memory.eviction_enabled` 默认 false，注册表按标签基数
  无界增长（仅 low_memory 预设开启）；`cache.engine.max_projects=0` 与
  `sqlite.max_project_clients=0` 表示不限且无上限校验。
- 修改方向：淘汰默认开启（空闲 3600s 淘汰、300s 清理、按需重建的既有
  语义不变）；新增 `[cache]` 校验并入 `AppConfig` 校验链：
  `max_projects` ≤ 4096、`chunk.query_result` 条目与字节非负区间、
  `max_project_clients` ≤ 256。0=不限的文档语义保留。
- 期望结果：默认配置下指标序列有界；误填极端值在启动期被拒绝而非
  运行期爆内存。

### T11 关系搜索器缓存容量显式化

- 现状：`RelationSearcher` 用解析层 `QueryCache::new(128)`——三个 LRU
  各 128 条、值是边向量，已是确定性有界，但容量为裸魔数且未与全局
  `[cache]` 概念区分，易误读为上千条结果缓存。
- 修改方向：提为模块级命名常量并注释其归属（解析层关系查询缓存，
  与索引侧结果缓存无关）；不接入全局配置（接入会把其放大到
  千条级，与此处小容量意图冲突）。
- 期望结果：容量来源可审计；不放大常驻。

### T12 文档与示例配置同步

- 修改方向：`deploy/configs/config.example.toml` 删除 `parse_concurrency`
  注释时同步补 `process_concurrency` 封顶说明、`cache.chunk.max_bytes`、
  `cache.query_result.max_bytes`；全局配置参考同步新项与默认值。
- 期望结果：示例配置与代码默认值逐项一致。

## 明确不改（本轮范围外，保留判断）

- simvec 本地向量常驻：mmap+HNSW 设计使 RSS 随向量数增长，本地分支未接
  量化/窗口配置；以 `hnsw_m`、`vector_size` 控制单点足迹为现有手段，
  本轮不新增引擎侧旋钮（需上游 API 支持）。
- SQLite 每连接 64 MiB 页缓存默认：有客户端数上限（T10 后 ≤256、默认 8）
  兜底，调低默认值以吞吐换内存的取舍保留给 `low_memory` 预设。
- `RelationRuntime` 与 `RelationBaseCache` 双副本物化：同一 epoch 两处
  各持分片 LRU，属架构级去重（统一快照所有权），本轮不做；
  T5/T6 的计价纠偏先使两处占用可预期，残余风险在实现日志中记录。
- Lua 插件内存：单 VM 64 MiB hook 上限 + 池 16/插件已有界；
  原生插件按受信任宿主扩展对待，不设限。
- 引擎 `ProjectCache` 按插入淘汰（非 LRU）：会淘汰热点项目致重建，
  属效率问题非内存超限问题，本轮不改。

## 验收

- 全仓编译与静态检查：`cargo clippy --all-targets --all-features` 通过，
  `cargo fmt` 无差异。
- 受影响包的单元测试全过，重点：config（预设/校验/合并）、orchestrator
  （分块缓存、查询缓存权重、base cache 链限、热更新波次）、codegraph
  （传递依赖等价性、分片路由总量、装载字节计价）、metrics（默认淘汰）、
  types（分片估算系数）。
- 等价性：传递依赖/被依赖查询、caller/callee 查询在改造前后结果一致
  （既有测试覆盖）；索引计数不变（既有管线测试）。
- 文档：`deploy/configs/config.example.toml` 与全局配置参考与代码默认值一致。

## 实施记录

- T1：`PROCESS_CONCURRENCY_CAP=12` 成为默认派生上限，`IndexOptions` 与热更新波次同步采用；`high_throughput_project` 保持 24。
- T2：`parse_concurrency` 从全局配置、项目补丁、合并、校验与预设中删除。
- T3：新增 `cache.chunk.max_bytes`（默认 32 MiB）；分块缓存改为条目+字节双限，同键替换扣旧字节，单条超预算不缓存；条目数 0 表示禁用（此前仍保留 1 条的语义已去除）。
- T4：新增 `cache.query_result.max_bytes`（默认 64 MiB）；moka weigher 以 `max(估算字节, 字节预算/条目上限)` 加权，双限同时生效；`low_memory` 预设同步收紧两处字节预算。
- T5：分片估算系数提高到堆量级（1024/2048/1024/256）；路由缓存九表改总量切分。
- T6：`TransitiveFileDeps` 只存直接邻接、查询时按原深度语义 BFS；`QueryOptimizedIndex` 不再克隆边向量，前向查询回落既有回退路径。
- T7：`RelationBaseCache` delta 链上限 10，超限丢弃条目走冷加载。
- T8：抽出 `trim_allocator_if_rss_above` 单一 helper，批间隙改用之且计数口径不变；关系终局后、收尾样本前与热更新波次间各新增回收点。
- T9：`SizedCache` 与 `LocalSymbolStore` 单条超预算不缓存、同键替换扣旧、条目容量压力同步淘汰。
- T10：指标淘汰默认开启；`[cache]` 校验接入主校验链（条目上限 100 万、引擎项目 4096），`sqlite.max_project_clients` 上限 256。
- T11：关系搜索器容量提为命名常量并注明与全局结果缓存的边界（核查后保留小容量）。
- T12：示例配置（example/minimal）与全局配置参考同步。

未改项按"明确不改"节执行：simvec 常驻、SQLite 连接级页缓存默认、
快照双副本物化、Lua 池、ProjectCache 淘汰策略。

验收（devs 服务器）：受影响 8 包 `cargo check --all-targets` 通过；
clippy 全目标通过（仅既有 `cce-storage-metadb-sqlite` 未用导入警告，与本轮无关）；
6 包共 2537 个单元测试全过；`cargo fmt --check` 通过。
