# 语义片段查询过滤与召回补货机制改造设计（决策定稿）

## 0 文档信息

| 项 | 值 |
| --- | --- |
| 主题 | 语义片段（dense chunk）查询的过滤能力评估收尾：统一 over-fetch 放大决策、引入自适应补货、消除跨后端/跨策略不一致 |
| 仓库 | `kkkqkx123/code-context-engine`，递归拉取含全部子模块 |
| 约束 | 遵循 `AGENTS.md`：代码与配置用英文、文档用简体中文、禁 `unwrap`（测试用 `expect`）、少用 `dyn`、代码注释不得引用计划编号 |
| 文档约定 | 每条结论给出 `路径:行号`；只描述意图与结构，不贴完整代码 |
| 决策状态 | 所有决策点均已拍板，无待定项；本文是最终决策，不再列备选项 |

## 1 背景与问题（事实基线）

语义片段查询指 `DenseStrategy` 到 `DenseRetrieval` 的向量召回，固定取 `PointKind::Chunk`。过滤分两类：

- **下推引擎**：`group_id`、`file_path`、`point_type`、`epochs`、`include/exclude_categories`、`exclude_test/generated/dependency`。本地由 `simvec_filter`（`cce-storage-vector-local/src/store.rs:174-246`）实现，Qdrant 由 `build_filter`（`cce-storage-vector-qdrant/src/retrieval.rs:50-159`）实现，语义真源是 `payload_matches_filter`（`cce-storage-common/src/lib.rs:373-440`），有契约测试（`cce-storage-common/tests/vector_backend_contract.rs`）锁定一致性。
- **后过滤**：`include_patterns`/`exclude_patterns` 经 `GlobFilter`（`retrieval/primitives/glob_filter.rs:45-90`）执行；`directory_prefix` 在两个向量后端都不下推（本地 `simvec_filter` 无此字段，Qdrant `test_build_filter_with_directory_prefix` 断言返回 `None`），只能在 `payload_matches_filter`（`lib.rs:403-413`）或 BM25 的 `directory_prefix_allows`（`strategies/bm25.rs:202-213`）里过滤。

现有补货机制有四类实质问题：

| 编号 | 问题 | 事实依据 |
| --- | --- | --- |
| A-1 | 放大倍数散落四处且互不知晓 | 策略层 `GLOB_OVER_FETCH_FACTOR=3`（`strategies/dense.rs:231`）、BM25 `×3` 且封顶 200（`strategies/bm25.rs:65-73`）、本地 `overfetch_limit` 固定 `×5`（`store.rs:168-172`）、Qdrant `×8` 封顶 1000（`retrieval.rs:325-329`） |
| A-2 | 无真正补货循环 | `apply_strategy_filters`（`dense.rs:238-257`）只是取更多再截断，过滤后不足 `limit` 就直接返回更少；注释称 "refill" 名不副实 |
| A-3 | `directory_prefix` 触发判断不一致 | dense 的 `needs_over_fetch` 只看 glob（`dense.rs:118-119`）且注释称已下推存储（与事实不符）；BM25 的 `needs_over_fetch` 包含 directory_prefix（`bm25.rs:66-68`） |
| A-4 | 本地无过滤时白白放大 | `overfetch_limit` 无条件执行，测试固化 `overfetch_limit(10,0)=70`（`store.rs:891`） |
| A-5 | 乘积效应不透明 | dense 带 glob 时策略层 `top_k×3` 传给存储层再 `×5`，实际放大 15 倍，上层无从推理 |
| A-6 | 测试缺口 | 只有 `overfetch_limit` 算术单测，没有"高选择性过滤后仍能填满 limit"的行为测试 |

**评估结论**：过滤能力本身覆盖常见场景，架构分层思想正确；但召回数量扩展是固定倍数的启发式补丁，缺选择性感知与自适应补货，倍数与触发条件分散、部分注释与实现不符、测试薄弱。高选择性文件模式过滤下不保证召回数量与完整性，这是必须修复的核心缺陷。

## 2 目标

- 放大决策集中化：一处定义、多方复用，消除四处硬编码与跨后端倍数不一致。
- 自适应补货：过滤后不足目标数时按确定性规则追加召回，直至填满或触及预算上限。
- 语义一致：`directory_prefix` 在策略层、两种向量后端、BM25 之间定性一致，注释与实现一致。
- 消除无过滤路径的无效放大，降低常规查询成本。
- 补齐行为测试，锁定"高选择性过滤填满 limit"的契约。

## 3 非目标

- 不改变过滤能力的种类，不新增过滤字段。
- 不把 glob 下推到存储层（keyword payload 无通配谓词，改造需改索引结构）。
- 不改原生插件 ABI、索引格式、payload 结构，避免强制重建索引。
- 不改混合融合、rerank、关系扩展、聚合的既有算法。
- 不引入 `dyn` 或 trait 对象；新增组件用具体类型与枚举参数。

## 4 设计决策总表（最终决策）

| 决策 | 最终决策 |
| --- | --- |
| D-01 | 保留现有全部过滤方式（glob、directory_prefix、content-type、category、epoch、group、point_type、file_path），**不新增、不删除**。评估结论为"基本满足功能需要"，问题在补货而非能力。 |
| D-02 | glob 继续在**策略层后过滤**（`GlobFilter`），不迁到存储层，不编译为正则下推。理由：本地 `SimFilter` 只支持 `match_value` 精确匹配（`store.rs:174-246`），Qdrant keyword payload 无通配谓词，且 glob 语义与后端 wildcard 不完全等价。 |
| D-03 | `directory_prefix` 统一**定性为后过滤**：两个向量后端都不下推。修正 `dense.rs:114-116` 关于"已下推存储"的注释；将 dense 的 `needs_over_fetch` 纳入 `directory_prefix`，与 BM25 对齐。 |
| D-04 | 固定倍数改为**自适应 refill 循环**：策略层主导，首轮取 `top_k × over_fetch_factor`，不足则按增量追加，最多 `refill_rounds` 轮，总候选受 `max_fetch_multiplier` 封顶。 |
| D-05 | 删除四处硬编码常量：`GLOB_OVER_FETCH_FACTOR=3`、BM25 `×3/200`、本地 `×5/10000`、Qdrant `×8/1000`。放大倍数与上限全部改为配置项 + 共享纯函数。 |
| D-06 | 在 `cce-storage-common` 新增共享纯函数 `internal_fetch_limit(requested, excluded_len, filter, config)`，两个向量后端**共用**，替代各自的放大逻辑；仅当存在内部后过滤负载（`excluded_files` 或 `directory_prefix`）时放大，否则 `fetch = requested`。 |
| D-07 | 在 orchestrator `retrieval/primitives` 新增 `RecallBudget` 具体结构体，集中产出"首轮数 / 增量 / 最大轮数 / 总预算上限"；dense 与 BM25 策略都调用它，不用trait对象。 |
| D-08 | 在 `SearchModuleConfig`（`cce-config/src/modules/search.rs:1076-1111`）新增 `recall` 子配置，全部字段带 `#[serde(default)]`，旧配置文件零修改可用。 |
| D-09 | 上限双保险：策略层总预算 `max(top_k × max_fetch_multiplier, top_k + 100)`；存储层内部 `min(requested × storage_factor + excluded_len + 32, storage_ceiling + excluded_len)`。 |
| D-10 | refill 多轮结果合并时按结果 id 去重（HNSW 近似检索不保证严格前缀单调），用 `HashSet` 判定，保持原始相对顺序。 |
| D-11 | 多轮检索只做**一次** embedding；`DenseRetrievalOutcome.vector_search_ms` 累加所有轮次耗时，新增 `recall_rounds` 指标用于观测补货是否触发。 |
| D-12 | 拒绝以下方案：glob 正则下推、存储层独占补货（glob 无法下推故不可行）、跨后端数据迁移、改变现存过滤语义。 |
| D-13 | 测试：契约测试补"高选择性过滤填满 limit"；新增策略层 refill 单测（不足补货、达上限停止、id 去重）；本地 `overfetch_limit` 单测改为共享函数单测。 |
| D-14 | 保持 `payload_matches_filter` 为语义唯一真源，后端下推仍是优化；共享函数只决定"取多少"，不改变"哪些行可见"。 |
| D-15 | 存储层放大配置通过 `DenseSearchQuery` 新增字段透传，不新增 `VectorStorage` 方法；`cce-storage-common` 不依赖 `cce-config`。 |
| D-16 | refill 循环遇到某轮返回空结果立即终止，不再追加轮次；多轮去重保留**首次出现**的结果及其顺序（首轮分数最高）。 |
| D-17 | `RecallBudget` 为同步纯计算组件，不持有 IO、不做异步；循环控制留在策略层。 |

## 5 详细设计

### 5.1 过滤能力边界（D-01/D-02）

维持四类过滤的全部入口：应用层的 `QueryOptions`（`query_options.rs:161-204`）、契约层 `SearchFilter`（`cce-storage-common/src/lib.rs:56-87`）与 `FulltextSearchOptions`（`cce-storage-common/src/fulltext.rs:90-120`）、扩展阶段的 `ExpansionPathFilter`（`expansion/path_filter.rs:13-52`）。不新增字段，不改 ABI。`ExpansionPathFilter` 服务于关系扩展的邻居过滤，与召回补货无关，本次不动。

### 5.2 召回预算组件 RecallBudget（D-04/D-07/D-09）

位置：`cce-orchestrator/src/query/retrieval/primitives/recall_budget.rs`，由 `primitives.rs` 导出。

职责：把"目标条数 + 是否存在后过滤 + 配置"翻译成一次 refill 循环的控制参数。输入为目标 `limit`、是否含 glob、是否含 `directory_prefix` 与 `RecallConfig`；输出为结构体字段：首轮 `first_fetch`、每轮增量 `step`、最大轮数 `max_rounds`、总预算上限 `max_fetch`。

确定性规则：

- 无后过滤时 `first_fetch = limit`，`max_rounds = 1`，即零放大、零额外轮次；这是消除 A-4 的关键。
- 有后过滤时 `first_fetch = max(limit × over_fetch_factor, limit + 16)`。
- 每次追加 `step`，并保证 `fetch` 单调增；`fetch` 达到 `max_fetch` 或轮数达到 `max_rounds` 时停止。
- `max_fetch = max(limit × max_fetch_multiplier, limit + 100)`，作为不可突破的总预算。

dense 与 BM25 都调用同一组件，只是 BM25 仍保留自己的 `term_weight_threshold` 召回侧阀门（`bm25.rs:171-173`），该阀门在补货循环内逐条判定，不与补货冲突。

### 5.3 自适应补货循环（D-04/D-10/D-11）

dense 策略层：先按既有流程算一次 embedding 并复用，构造一次基础 `SearchFilter`（epoch 合并后保持不变）。在循环内以递增的 `fetch_k` 调用 `DenseRetrieval::search`，对每轮结果执行 `GlobFilter`；合并各轮结果按 id 去重，累计到 `limit` 即停，否则按 `RecallBudget` 追加。最后仍执行截断到 `limit` 与 `query_truncated` 标记。

BM25 策略层：循环内以递增 `limit` 调用 `fulltext.search`，`FulltextSearchOptions` 其余字段不变；对每轮结果执行 `GlobFilter`、`directory_prefix_allows` 与 term-weight 地板判定，合并去重后截断到 `base_limit`。

关键约束：

- embedding 只算一次，循环只重复后端检索；向量 `clone` 成本可忽略。
- 每轮后端返回的候选已经过存储层内部过滤（`payload_matches_filter`）与阈值，循环内不再重复阈值判定。
- 合并去重必须用 `HashSet`，因 HNSW 近似检索不保证 top-N 严格前缀单调（D-10）；重复 id 保留首次出现的结果与顺序，首轮分数最高（D-16）。
- 某轮返回空结果立即终止循环，不再追加（D-16）。
- `vector_search_ms` 与 BM25 耗时累加各轮；`recall_rounds` 进入 `QueryStageTimings` 与 tracing，便于观测补货触发频率（D-11）。

### 5.4 存储层共享 overfetch（D-06/D-09/D-14）

在 `cce-storage-common/src/lib.rs` 新增纯函数 `internal_fetch_limit`，参数为 `requested`、`excluded_len`、对 `SearchFilter` 的只读引用与放大配置，返回实际向引擎请求的条数。

判定逻辑：

- 内部后过滤负载 = `excluded_files` 非空（本地后过滤需槽位）或 `directory_prefix` 存在（两后端都后过滤）。
- 无负载时返回 `requested`，不做任何放大。
- 有负载时按 `min(requested × storage_factor + excluded_len + 32, storage_ceiling + excluded_len)` 放大。

本地 `LocalVectorStore::search_dense`（`store.rs:451-545`）删除私有 `overfetch_limit`，改用共享函数；`sim_query` 与 `with_knn` 都以共享函数返回值构建。Qdrant `search_dense`（`retrieval.rs:304-380`）同样改用共享函数，`directory_prefix` 的本地 `retain` 后 `truncate` 到 `query.limit` 保持不变。两后端放大口径由此完全一致，A-1 的 ×5/×8 分歧消除。

`excluded_files` 在本地是后过滤、在 Qdrant 是下推 `must_not`。本设计接受 Qdrant 在该字段上的轻微过度放大，换取单一共享实现与语义一致；不改变 `payload_matches_filter` 的可见性判定。

放大配置由 `DenseSearchQuery` 新增的字段承载（D-15）：在查询构造点（`core/dense.rs:56-66`）把 `RecallConfig` 中与存储层相关的两个值写入该字段，两个后端从查询对象读取并传给共享函数。这样 `cce-storage-common` 只依赖 serde 与 `cce-types`，不反向依赖 `cce-config`，也不新增 `VectorStorage` 契约方法；`DenseSearchQuery::new` 保持既有签名，新字段用默认值初始化，避免波及现有调用点。

### 5.5 directory_prefix 一致性（D-03）

三处改动：`dense.rs:114-116` 注释改为"glob 与目录前缀都在策略层后过滤，故需补货"；`needs_over_fetch` 判定加入 `!options.directory_prefix.is_none()`，与 `bm25.rs:66-68` 对齐；`cce-storage-common/src/lib.rs` 中 `directory_prefix` 的文档注释明确"后端不下推，属后过滤"。

### 5.6 配置项（D-08）

在 `SearchModuleConfig` 新增 `recall` 子配置（`RecallConfig`），字段与默认值：

| 字段 | 默认值 | 含义 |
| --- | --- | --- |
| `over_fetch_factor` | 3 | 有后过滤时首轮放大倍数 |
| `refill_rounds` | 3 | 策略层最多补货轮数（含首轮） |
| `max_fetch_multiplier` | 10 | 策略层总预算相对 top_k 的上限倍数 |
| `storage_over_fetch_factor` | 2 | 存储层内部放大倍数 |
| `storage_fetch_ceiling` | 10000 | 存储层内部放大的绝对上限（不含 excluded 槽位） |

全部字段使用 `#[serde(default)]`，旧配置无需变更。配置从 `SearchConfig` 透传到策略与存储调用点；存储层通过调用参数接收，不直接依赖配置 crate，维持 `cce-storage-common` 依赖方向。

## 6 修改顺序

1. 配置层：新增 `RecallConfig` 与 `SearchModuleConfig.recall`，补默认值单测。
2. 契约层：`cce-storage-common` 新增 `internal_fetch_limit` 纯函数与单测；更新 `directory_prefix` 文档注释。
3. 存储层：本地与 Qdrant 改用共享函数，删除私有放大常量与本地 `overfetch_limit`。此为行为等价替换，先单独验证。
4. 预算组件：新增 `RecallBudget` 与单测。
5. 策略层：dense 先接入 refill 循环与 `directory_prefix` 判定；再接入 BM25。修正注释。
6. 观测：新增 `recall_rounds` 指标与耗时累加。
7. 测试：补契约测试与策略层行为测试；更新被删除常量的旧断言。
8. 文档：`docs/spec` 或架构文档同步过滤与补货语义（若现有文档涉及旧倍数）。

## 7 测试计划

- 契约测试 `vector_backend_contract.rs`：新增"高选择性 directory_prefix + 少量命中"用例，断言两后端都返回填满 limit 的可见点；新增"excluded_files 大量覆盖"用例，断言父行被替换后仍填满。
- 共享函数单测：无负载返回 requested；有负载按公式放大且不超过上限；`excluded_len` 巨大时槽位正确。
- `RecallBudget` 单测：无后过滤时 `max_rounds=1`、首轮不放大；有后过滤时首轮与上限公式正确；`fetch` 单调增。
- 策略层 refill 单测（本地后端 + fixture）：构造 glob 首轮命中不足，断言第二轮召回补足到 limit；构造始终不足，断言轮数达上限即停、结果按 id 无重复；断言 `recall_rounds` 与耗时累加正确。
- 回归：既有的 `raw_filter` 拒绝、`payload_matches_filter` 各过滤语义、epoch 继承视图测试全部保持通过。

## 8 验收标准

- 带 glob 或 directory_prefix 的 dense 查询，在过滤命中率很低时仍返回 `top_k` 条（除非可见候选本身不足或触及预算上限）。
- 不带任何后过滤的 dense 查询，存储层请求条数等于 `limit`，无放大。
- 本地与 Qdrant 在相同 `SearchFilter` 下向引擎请求的条数由同一函数算出，口径一致。
- 四处硬编码放大常量全部消失；`directory_prefix` 的注释、判定、实现三处一致。
- 一次查询只做一次 embedding；`recall_rounds` 可在 tracing 与阶段耗时中观测。
- `cargo clippy --all-targets --all-features` 与 `cargo fmt` 通过；相关单测、契约测试、策略层行为测试全部通过；无新增 `unwrap`、无新增 `dyn`。

## 9 风险与回退

- **成本风险**：refill 会重复调用后端检索。通过 `max_rounds`、`max_fetch_multiplier` 与"仅在有后过滤时启用"三重约束控制；`recall_rounds` 指标用于线上观测放大触发频率。
- **近似检索非单调**：以 id 去重容忍 HNSW 多轮结果的非前缀性，不假设严格单调。
- **Qdrant excluded_files 过度放大**：已接受，因其换来单一共享实现；若需优化，可后续给共享函数传"字段是否下推"标志，本次不做。
- **回退路径**：配置层新增字段带默认值，回退只需把 `over_fetch_factor` 设为 1、`refill_rounds` 设为 1、`storage_over_fetch_factor` 设为 1，即回到近乎无放大的行为；无需改代码结构。
