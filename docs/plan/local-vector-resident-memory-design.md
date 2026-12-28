# 本地向量引擎常驻内存改进设计（simvec mmap 与图常驻）

## 背景

上一轮内存治理中本地向量分支被列为范围外残留：嵌入式引擎（simvec 0.2.2，
mmap + WAL + HNSW）无任何常驻字节上限配置，索引规模增大后驻留随向量数
线性增长。本设计的任务是给出独立改进方案。核查结论先行：**引擎本身已具备
解决手段（量化、内存布局、字节配额、构建预算），项目封装层未接通**——
本设计的主线是接通这些能力并给出默认与预设策略，而非更换引擎。

## 现状（证据）

封装层 `cce-storage-vector-local/src/store.rs` 的 `LocalVectorStore::open`/
`open_at` 只做三件事：以默认 `StorageConfig` 打开引擎
（`LocalVectorEngine::open`）、用 `CollectionConfig::new(dim, distance)`
建集合、可选覆盖 HNSW 的 `m/ef_construct/ef_search/full_scan_threshold`。
项目配置 `LocalVectorConfig`（`cce-config/modules/storage.rs`）也只有
`data_dir/vector_size/distance_metric` 与上述四项 HNSW 参数。
量化（`QuantizationConfig`）与 WAL 等仅存在于 Qdrant 分支配置与实现中，
本地分支完全未接。

simvec 0.2.2 的常驻构成（逐项核查引擎源码）：

| 构成 | 布局 | 对 RSS 的性质 |
|---|---|---|
| HNSW 服务图（冻结分段） | 堆内常驻视图（`segment_hnsw`，注释明确 "Graph files stay heap-resident by construction"，且已加载分段以 resident 视图服务） | 匿名页、不可回收；随存活点数 × 邻接规模增长（默认 `m=16`，0 层 2m 邻接） |
| 向量列（f32 原始向量） | mmap 文件；默认布局 `Cached` | 打开时 `warm_mmap` 逐页触碰全文件（`populate_on_open` 对 Cached 为真），文件页在刚打开即近全量计入 RssFile；之后可被内核逐出但无主动回收 API |
| 量化码（若启用） | mmap，布局可独立选 `Cold/Cached/Pinned`（跟随向量列默认） | 当前恒关闭，空间未用 |
| payload 页 | mmap + 按页解码 | 文件页可回收；查询命中时载荷值在封装层再克隆进 `HashMap` 解码（`store.rs` 搜索路径） |
| WAL/构建期 | `StorageConfig` 默认 `build_memory_budget_bytes=None`（不限） | 索引构建/量化构建的 transient 峰值无闸；构建线程池默认串行（1 检查点池） |

关键量级（dim=1024、m=16）：原始向量 4096 B/点；仅向量列在 Cached 默认下
打开即驻留约 4 KiB/点（10 万点 ≈ 410 MiB 文件页）；图驻留另计
（每点两层邻接 id 数组量级，数百字节至 KiB 级）。还有两个放大项：
其一，每项目一个引擎实例（`vector.rs` 按项目配置打开，数据根为该项目
`<sqlite_parent>/vectors`），引擎级 `ProjectCache` 上限 16 时向量侧
同理可叠 16 份；其二，图对不可回收的匿名页压力最敏感，文件页可被
内核在统一回收下逐出，"RSS 高"不全等于"不可压"——归因必须分开
`RssFile` 与匿名页（`cce_utils::rss_file_kb` 已可测，后者 = 总 RSS − 文件页）。

引擎已具备但未接的能力（均以 0.2.2 公开 API 核实）：

- 集合级量化 `quantization_config`：标量（int8，quantile）、乘积
  （压缩比 X4–X64）、二值（1 bit/维）；量化搜索走"粗筛 k×oversample +
  精确向量重排"，`rescore` 默认开、oversample 可配。
- 元素编码 `dtype`（f16/uint8/binary）与空间级内存布局
  `Memory::{Cold, Cached, Pinned}`（稠密向量禁止 Pinned）；`Cold` 不在
  打开时预触文件，首次用到的页才驻留。
- 集合字节配额 `max_points`、`soft_bytes`（仅警告降后台工作）、
  `max_bytes`（硬限，超限拒绝增长）；引擎级 `StorageConfig` 的
  `build_memory_budget_bytes`（超预算跳过图/量化构建、保留精确扫描服务）。
- IVF 索引档（无图 ANN），作为超大规模的备选档位存在。

## 设计目标

- 本地向量常驻有确定性预算口径：配置给出字节预算，封装层据此映射到
  引擎配额/量化/布局三类既有机制，超预算行为明确（拒绝/降级/警告三选一，
  按机制语义）。
- 默认行为不变：未显式配置的集合保持精确 f32 + 现有 HNSW，
  召回特性零变化；一切改变存储足迹的选项都是建集时生效的显式选择，
  变更需全量重建（与项目既有"切换后端需全量重建"纪律一致）。
- 按机制分账呈现：索引阶段结果与状态中既有水位可区分图匿名页与文件页。

## 方案（分阶段，后阶段以本阶段验收为入场门）

### P0 布局与配额接通（不改向量精度）

1. `LocalVectorConfig` 新增三项：`memory_placement`（`cold|cached`，
   默认 `cached` 保持现状）、`memory_budget_bytes`（0=不限）、
   `storage_build_memory_budget_bytes`（0/none=引擎默认不限）。
2. 建集时把布局写到稠密空间（`with_memory`），`memory_budget_bytes`
   映射为集合 `soft_bytes`（80%）与 `max_bytes`（100%）双配额；
   引擎改用 `LocalVectorEngine::open_with_storage` 打开并注入构建预算。
   既有集合打开时布局/配额属建集配置，不追改已落盘段落——配置与既有
   集合不一致时按现有"维度不一致"先例报错要求重建，不静默忽略。
3. `low_memory` 预设：布局 `cold`、预算按主机内存派生值（取 `MemTotal`
   的 1/8 封顶 1 GiB，推导方式同 RSS 阈值既有模式）、构建预算同量级。
4. 结果可见：启动与索引完成日志输出当前集合点数与估算足迹
   （点数 × (dim×4 + 图邻接估算)），超软配额即引擎警告通道透出。

期望：Cold 布局下"打开即全量驻留文件页"的行为消失，空闲驻留只剩
图匿名页与已触文件页；预算超限在写入期确定性失败而非运行期爆内存。

### P1 量化接通（改变精度档，显式选择）

1. 共享 `QuantizationConfig` 增 `Binary` 变体（现仅 Scalar/Product/Disabled）；
   本地分支的合法映射钉死：标量仅 `int8`（`int16` 在本地分支校验期拒绝，
   理由写明引擎不支持，避免静默降级）、乘积 `x8/x16/x32/x64` 映射到
   同名压缩比（`x128` 拒绝，引擎最高 X64）、二值直映射。
   Qdrant 分支同步补 Binary 的请求体映射（值域以其 API 为准）。
2. `LocalVectorConfig` 新增 `quantization`（默认 `Disabled`）与
   `quantization_oversampling`（默认 None=引擎默认、重排恒开），
   建集时写入集合级量化配置，码布局跟随 P0 的 `memory_placement`。
3. 搜索侧：`search_dense` 在量化启用时显式设定 per-query 的
   oversampling（若配置给出），rescore 保持引擎默认（开）；不新增
   绕过重排的开关，避免静默召回塌陷。
4. 预设：`low_memory` 默认标量 int8 + Cold；`balanced`/`high_throughput`
   默认关闭（召回优先，与现状一致）。

期望：标量 int8 下向量列足迹降至 1/4（1024 维 4096B→1024B/点）且
精确向量仅在重排候选上触页；乘积 X32 达 32 倍压缩。二值档供超限
场景兜底（128 B/点 @1024 维）。

### P2 构建峰值与图足迹收敛

1. HNSW `max_indexing_threads` 接 `process_concurrency` 同源封顶值
   （12），避免全核建图 transient 与索引并行叠加。
2. 图足迹的配置面收敛为既有 `hnsw_m`（校验上限已有 128），并在文档中
   给出"每点足迹 ≈ 向量 4·dim B + 图 ≈ 2m·8B×层数"的估算口径，
   作为预算（P0）与点数上限（可选 `max_points` 映射）的换算依据。
3. 超大规模档位评估 IVF：仅当基准证明图匿名页成为主导项时立项
   （届时需补 `index` 档选择与训练参数配置），本设计不预先引入。

### P3 外部后端的分界指引（非自动切换）

当估算足迹超过预算或超过主机内存的既定比例时，启动期告警建议改用
Qdrant 后端（既有 `vector_backend` 切换路径，含全量重建纪律），
不做自动切换——后端选择属部署决策，自动迁移的风险大于收益。

## 风险与纪律

- 建集生效、不可热改：布局/量化/配额写在集合配置中，变更即重建；
  封装层的维度不一致报错模式扩展到这三项，绝不自动删除旧集合
  （现仅 CorruptData 路径有重建逻辑，保持其边界）。
- 召回回归：量化改变搜索路径与分数分布，融合侧的 `hnsw_ef` 与阈值
  行为随之变化；上线前需以既有基准做 recall@10 与延迟对比，
  阈值判定写入验收，不达标不启用（代码保留、默认仍关闭）。
- 配额双义：`max_bytes` 是引擎按其内部估算的落盘字节口径，不是
  RSS 口径；文档须明确"预算防的是规模失控"而非"承诺 RSS 上限"，
  RSS 侧的硬顶仍由部署层（cgroup/systemd）承担，与项目总方针一致。
- 多项目叠加：每项目独立引擎的分解状态不变，预算为单项目口径；
  进程级总量由 `cache.engine.max_projects` 与部署层共同约束，
  本设计不引入跨引擎总账（与快照注册表方案的单例化问题正交）。

## 涉及文件（预估）

- `crates/core/cce-config/src/modules/storage.rs`：
  `LocalVectorConfig` 新字段与校验、`QuantizationConfig` 增 Binary、
  `MemoryPreset::low_memory` 联动（`global.rs`）、项目补丁合并（`project.rs`/`merge.rs`）。
- `crates/infra/cce-storage-vector-local/src/store.rs`：
  `open_with_storage`、建集配置组装、既有集合一致性校验扩展、
  搜索侧 oversampling 注入、足迹估算与日志。
- `crates/infra/cce-storage-vector-qdrant/src/operations.rs`：
  Binary 请求体映射（仅补变体分支）。
- `deploy/configs/config.example.toml` 与全局配置参考：新项与口径说明。

## 验收标准

- 常驻分账可测：基准档位（既有 `local_vector_store` bench 与管线档位）
  给出打开后、查询后、构建后的 RssFile 与匿名页分解；
  Cold 相对 Cached 的打开驻留差值与向量文件大小同量级（证明预触消除）。
- 预算生效：`memory_budget_bytes` 设为小值时，写入在达限后按配额语义
  确定性失败且已写入数据可正常查询；构建预算生效时超限集合保持
  精确扫描可服务（搜索路径指标可证）。
- 量化召回：同一语料上量化档与精确档的 recall@10、延迟 p95 对比在案；
  标量档召回损失须低于预设阈值方可在 `low_memory` 预设默认启用。
- 兼容纪律：既有集合在新旧配置不一致时显式报错要求重建（维度同款待遇）；
  默认配置（全关）下既有契约测试 `vector_backend_contract` 全过。

## 核查修正（实施依据）

主线成立：引擎能力真实存在（逐项核对 simvec 0.2.2 公开 API 与源码）、
默认行为不变、建集生效、分阶段与召回门均合理。以下修正已在实施中落地：

- 布局写入点修正：集合配置没有布局 setter，须改默认稠密空间的布局字段；
  量化码布局在量化配置上独立可设，跟随列布局写入。
- 一致性比较必须归一化：旧集合的布局缺省值语义即缓存布局，量化码缺省
  跟随列布局；不归一化会让默认配置误报一切旧集合需重建。距离不一致
  原先未校验，一并纳入（落盘值恒正确，无误报）。
- 量化足迹表述修正：量化不删除原始 f32 列（重排需要权威向量），配额
  估算同时计入原始列与码；常驻收益来自 cold 布局的按需触页而非列替换。
  每点图足迹以引擎自身准入估算口径为准，不另行手算。
- 配额是高水位准入估算：覆盖写新槽位、删除不回缩，长期 churn 集合会
  误触硬顶；保留双配额映射，但预算须按稳态足迹加 churn 余量 sizing，
  配置注释写明。
- 线程接线修正：索引并发配置不在数据库配置内、封装层拿不到。改为本地
  配置显式线程上限字段，服务装配时以索引并发同源封顶值注入，其余入口
  保持引擎默认串行。
- `low_memory` 预设不默认开量化：召回验收（recall@10 与延迟对比）在案
  前，预设只启用 cold 布局与预算；量化代码保留、显式配置可用。
- 补漏：集合被外部删除后的重建路径原用裸默认配置，会丢弃建集设置；
  改为复用开库时的完整建集配置。开库足迹日志直接用引擎准入估算与软
  配额状态，超限或超主机内存半数时告警建议远程后端，不自动切换。
