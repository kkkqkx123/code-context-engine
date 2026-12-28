# 内存治理问题分析与改造设计

## 背景与实测依据

项目当前没有进程级硬性内存上限（无 cgroup 自动探测、无 `RLIMIT_AS`、无 jemalloc/mimalloc 全局分配器），内存治理依赖批处理流控、缓存容量、存储引擎配额与批间隙回收的组合。

真实语料（rust-lang/rust library 子树 2,088 文件）的驻留实测见 `docs/tests/rss_attribution_plan.md`：

- 批后 2.43 GiB、批峰 2.60 GiB、关系终局后 2.57 GiB；合成 large 档（50,000 文件）最终 2.36 GiB。
- 批后驻留分解：glibc arena 滞留约 0.9 GiB（37%）、BM25 writer 内容约 0.45 GiB（19%）、元数据与存活残留约 1.0 GiB、向量引擎约 0。
- 纯环境变量对照 `MALLOC_TRIM_THRESHOLD_=32768 MALLOC_ARENA_MAX=4` 使批后下降 0.9 GiB 至 1.52 GiB，索引计数零差异，wall 增加约 10%。
- 分段提交（2048→512）使 bm25 提交次数 10→20，但峰值与基线同量级；`writer_memory_budget = 50MB` 只决定段大小，不是峰值杠杆。
- 文件型元数据整库 465 MiB（另一次配额跑 715 MiB），页缓存与 mmap 是 GB 级常驻分量。

## 问题清单

### 1. 默认保留可归还的分配器滞留，且回收动作重复

`orchestrator.batch.arena_trim_rss_threshold_kb` 与 `rss_ceiling_kb` 默认均为 0，批间隙不做 `malloc_trim`，默认保留约 0.9 GiB 可回收的 glibc arena 滞留。同时两个阈值命中时在同一位置连续调用两次 `trim_allocator_pages()`，存在重复回收调用与重复计数。

`rss_ceiling_kb`  governor 除回收告警外，还会在后续批次将处理并发按 2 的幂折半（`governor_throttled_batches` 计数），是唯一有效的背压动作；配置注释只写了"回收与计数"，与实际行为不符。

### 2. 多项目与查询侧的无界驻留容器

- `ProjectCache<T>` 是无淘汰的 `HashMap<i64, Arc<T>>`，引擎中存在九份实例（编排器、插件注册表、查询结果、热更新、操作协调、关系运行时、进度跟踪、重试队列等）。`cache.engine.max_projects` 注释承认其尚未生效，各项目的 `QueryCache`（每项目 1000 条结果）随之线性累加。
- `SqliteClient::project_clients` 无淘汰地缓存每个项目的客户端。每个文件型客户端打开写、读两条连接，每条连接都设置 64 MiB 页缓存与 256 MiB mmap，单项目理论页缓存 128 MiB + 映射 512 MiB，随项目数线性放大。
- `RelationBaseCache` 以 `DashMap` 无淘汰保存每个项目的完整关系快照，并写死默认分片配置（256 MiB LRU 预算、4 shards、4096 路由缓存）。

### 3. 配置项存在空转、重复与硬编码

- `[cache]` 统一缓存节中只有 `query_result` 被引擎消费；`chunk`、`sqlite`、`bm25_reader`、`symbol_resolution`、`query_embedding` 均为死配置，实际生效的是旧位置的 `[orchestrator.cache].chunk_cache_size`、`[database.sqlite]`、`[database.bm25.index_manager]`、`[symbol_resolution]` 与 `CachedEmbedder` 中的硬编码常量（512 条 / 600 秒）。
- `[relation.shard]` 的 `shard_lru_shards`、`shard_lru_bytes`、`shard_query_shards`、`route_cache_entries` 在关系快照所有构造点都被 `ShardQueryConfig::default()` 覆盖，仅 `max_shard_items` 生效；低内存预设的分片 LRU 缩减因此不生效。
- `CCE_DB_SQLITE_TEMP_STORE` 与文档中的 `temp_store` 从未被解析，连接时硬编码 `PRAGMA temp_store = MEMORY`。
- Lua 插件的 64 MiB 单 VM 上限是编译常量，池上限为 16 个 VM/插件（单插件理论约 1 GiB）；原生插件在宿主进程内无内存限制。

### 4. 低内存预设不完整且存在反向放大

`AppConfig::low_memory()` 只覆盖批处理、关系产物块与符号工作集，未触及 SQLite 页缓存/mmap、BM25 writer 预算、`[cache]` 与 RSS 阈值；`RelationConfig::low_memory()` 反而把 `index.max_relations_per_file` 从默认 10000 放大到 `small_codebase()` 的 50000。预设仅有 Rust API，配置文件与环境变量没有启用入口。

### 5. 默认并发叠加抬高峰值

默认 `batch_stage_overlap = true` 且 `embedding_microbatch_concurrency = 4`，允许向量/全文/摘要三阶段重叠与四个嵌入微批在途，直接抬高批内 transient 高水位；而批峰值由 transient 高水位决定（批大小 50/100/200 的峰值呈 2.64/2.60/3.17 GiB 梯度）。

## 设计原则

- 确定性上界优先于事后告警：可淘汰的派生缓存必须有容量上限，参与正确性的数据（符号表、元数据库、关系快照内容）只做配额与落盘，不做静默驱逐。
- 单一事实来源：每类缓存容量只保留一个权威配置路径，删除重复或空转字段。
- 默认安全：默认值按主机内存推导，低内存预设覆盖所有主要驻留旋钮，且提供配置文件/环境变量入口。
- 正向实现：不保留历史兼容路径，不新增"新版"模块，直接在原模块内修正。

## 改造方案

### 一、批间隙回收去重与内存自适应默认值

在 `BatchConfig` 中按主机 `MemTotal` 推导默认阈值：条件 trim 取 `min(MemTotal/4, 2 GiB)`（KiB），governor 上限取 `min(MemTotal/2, 8 GiB)`（KiB）；非 Linux 或无法读取时保持 0 关闭。两者均可在配置中显式设为 0 关闭。

批间隙只采样一次 RSS：优先判断 governor 上限（回收、告警、计数并触发后续批次降并发），否则再判断条件 trim 阈值；同一间隙最多执行一次 `malloc_trim`。修正 governor 字段注释以反映真实降并发行为。

### 二、有界化多项目缓存并接通引擎配额

为 `ProjectCache<T>` 增加容量上限与访问/插入顺序追踪，超出上限时淘汰最旧项目条目；在建缓存时统一传入 `[cache.engine].max_projects`（默认 16，0 表示不限）。被淘汰的组件在下一次访问时按既有懒加载路径重建，在途 `Arc` 持有人不受影响。

为 `SqliteClient` 的项目客户端缓存增加 `max_project_clients`（默认 8）与最旧淘汰；淘汰后关闭该项目的写/读连接并释放页缓存与映射。项目客户端的 `SqliteConfig` 继承根客户端的缓存与映射参数，保证 schema 与 PRAGMA 一致。

新增 `SqliteTempStore` 枚举（`file` / `memory`）作为 `[database.sqlite].temp_store` 字段，默认 `file`，并接通 `CCE_DB_SQLITE_TEMP_STORE` 环境变量与连接 PRAGMA，消除硬编码 `MEMORY`。

### 三、收敛 `[cache]` 统一配置，消除空转旋钮

- `[cache.chunk].max_entries` 成为分块缓存容量的唯一路径；`OrchestratorConfig.cache.chunk_cache_size` 与 `[orchestrator.cache]` 删除，项目级分块缓存覆写合并到 `[cache.chunk]`。
- `[cache.query_embedding]` 的 `max_entries` 与 `ttl_secs` 传入 `CachedEmbedder`，取代硬编码常量；`[cache.enabled]` 同时控制分块缓存与查询嵌入缓存的启用。
- 删除与旧位置重复的 `[cache.sqlite]`、`[cache.bm25_reader]`、`[cache.symbol_resolution]`；其权威配置分别为 `[database.sqlite]`、`[database.bm25.index_manager]`、`[symbol_resolution]`。
- `[cache.engine].max_projects` 按第二节接通。

### 四、接通 `[relation.shard]` 到所有快照构造点

为 `ServerRelationSnapshotPublisher`、`RelationBaseCache`、`RelationUpdateProcessor` 与导出处理器提供分片配置注入，统一用 `[relation.shard]` 替代写死的 `ShardQueryConfig::default()`；发布、压缩、恢复、导出、热更新五条路径使用同一份配置。

### 五、修正低内存预设并提供配置入口

`RelationConfig::low_memory()` 改用更低的单文件关系与语义事实上限（而非放大到 50000）。`AppConfig::low_memory()` 同时下调 SQLite 页缓存与 mmap、BM25 writer 预算、查询结果/嵌入缓存容量、引擎与项目客户端缓存上限，启用指标淘汰与批间隙回收。

在 `AppConfig` 增加 `memory_preset` 字段（`balanced` / `low_memory` / `high_throughput`）并支持 `CCE_MEMORY_PRESET` 环境变量；在加载流程中、文件解析之后与其余 `CCE_*` 覆盖之前应用预设，使显式环境变量仍可覆盖预设中的单项。

### 六、保持默认并发权衡与插件信任边界

`batch_stage_overlap` 与 `embedding_microbatch_concurrency` 的默认值保留为吞吐优先，但低内存预设显式关闭重叠并把微批并发降为 1；内存压力由自适应回收、governor 降并发与有界队列共同承接。

Lua 沙箱的 64 MiB 单 VM 上限与 16 个 VM 池上限本身已构成有界约束，原生插件按受信任宿主扩展对待，本轮不引入新的插件内存配置。

## 验证方案

- 单元测试：覆盖批间隙单次回收优先级、项目缓存与 SQLite 项目客户端淘汰顺序、临时存储 PRAGMA 解析、配置项接通与预设应用、分片配置传递。
- 编译与格式检查：`cargo clippy --all-targets --all-features`、`cargo fmt`。
- 基准口径（devs）：在同一 rust-library 档对比计数（实体、向量、BM25 文档、关系节点边、两类裁剪）与阶段水位（扫描后、批后、关系后、终局、批峰），确认计数不变且批后与峰值下降；另跑 `CCE_MEMORY_PRESET=low_memory` 档验证各旋钮实际生效。
