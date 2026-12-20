# 易变变量、运行态声明与文件 Watcher 设计方案

## 1. 背景与范围

本方案基于当前基线提交 `c109fa72`（update token estimation）。该提交把 token estimator 确立为一等运行期配置：为 `TokenEstimationConfig` 与 `TokenizerSpec` 增加结构化校验，把 estimator 指纹纳入 `ChunkingConfig::fingerprint`，并让 `chunking_fingerprint` 与内存 chunk 缓存键随 tokenizer/系数变化而失效。这一改动暴露出一个贯穿全链路的问题：**系统中存在大量"易变状态"，其身份、指纹、持久化边界和三端可见性此前没有统一约定**。

本方案讨论三个彼此关联的主题，它们是同一条链路的三个切面：

- **易变变量处理**：运行期可变化的值（estimator 口径、关系图的运行时符号、实体本地计数）如何界定稳定/易变边界，如何不污染指纹与跨会话数据。
- **运行态声明的展示**：把"当前生效的运行态"聚合成单一声明，在 Web 前端、桌面端（用户口径中的 tui，代码为 `cce-desktop`/GPUI）与无头 CLI（`cce-cli`）三端一致呈现。
- **文件 watcher**：作为易变状态变更的主要入口，如何分类变更、抑制抖动、降级自愈，并把结果回写到运行态声明。

三者的关系：易变变量定义"什么在变"；watcher 负责"感知变化并驱动更新"；运行态声明负责"把变化后的状态讲给三端听"。设计必须让三者共享同一套字段语义，避免出现"内核已知、某端不可见"的断层。

遵循项目规范：无向后兼容负担，优先长期可维护；文档以自然语言描述，不嵌入完整代码；类型设计优先确定类型、最小化 `dyn`；任何 `unsafe` 与动态分发仍需按 `docs/archive` 约定登记。

## 2. 术语与现状盘点

### 2.1 稳定态与易变态

| 类别 | 载体 | 现状语义 | 边界 |
| --- | --- | --- | --- |
| 稳定身份 | `StableSymbolKey` / `SymbolKey`、`VirtualSymbolId` | 由源码属性推导，跨重启稳定 | 参与指纹、可持久化、可跨会话比对 |
| 进程内易变 | `EntityId`、`callee_symbol` 的 `symbol_id` | 进程本地计数器，streamed 与 complete 构建路径取值不同 | 不进指纹、不落盘、不跨会话 |
| 运行期可切换配置 | estimator 系数、tokenizer 选择、chunking 配置 | 由 `AppConfig` 装配，热更新可改 | 进 `chunking_fingerprint` 与缓存键，但需与源码内容指纹解耦 |
| 运行态计数/纪元 | `config_version`、`relation_epoch`、`data_epoch`、`events_processed` | 单调递增，标识"第几代产物" | 只做进度对齐，不参与内容指纹 |

现状中"易变"一词在代码注释里指代两类完全不同的东西：一类是**不进指纹的运行时符号**（`snapshot_artifact.rs`、`canonical.rs` 中把 `callee_symbol` 置空后再算指纹），另一类是**必须进指纹的运行期配置**（`ast_to_nl.rs` 的 estimator 指纹）。二者都叫 volatile，但处理方向相反。这是本方案首先要消除的语义歧义。

### 2.2 三端展示现状

三端读取的是同一套 API 模型，但暴露字段与呈现能力不一致：

| 运行态字段 | API 模型 | Web 前端 | 桌面端 | 无头 CLI |
| --- | --- | --- | --- | --- |
| `config_version` | `ProjectLlmUpdateResponse`、`ProjectConfigGetResponse` 等均带 | 卡片内展示 | 以 stat_line 展示 | `config info` 不展示 |
| `hot_reload_applied` | 更新类响应带 | 以徽标展示 | 未单独呈现 | 仅以文案体现 |
| `ephemeral` / `ephemeral_note` | 概览与更新响应带 | 徽标 + 说明 | 说明文本 | 不展示 |
| watch `active` / `events_processed` / `watched_dirs` / `started_at` | `WatchStatus` 带 | 完整展示 | 完整展示 | 完整展示 |
| watch `relation_epoch` / `data_epoch` | `WatchStatus` 带 | 展示（前端用类型断言强转） | 不展示 | 不展示 |
| watch 运行模式（降级态） | **模型缺失** | 不可见 | 不可见 | 不可见 |
| 关系重建中项目 | `HealthStatus.relation` 带 | 需单独取 health | 需单独取 health | `status` 已展示 |

最突出的缺陷是：`WatchStatusTracker` 内部维护 `mode`（`Stopped`/`FileWatch`/`PeriodicScan`/`Paused`/`Error`），但对外 API 模型 `cce-api` 的 `WatchStatus` 没有该字段。也就是说，当 watcher 因事件风暴降级为周期扫描时，**三端都无从得知当前处于降级模式**，只能看到一个仍然 `active=true` 的状态。这是"内核已知、各端不可见"的典型断层。

前端 `watch/+page.svelte` 对 `data_epoch` 使用 `as unknown as { data_epoch?: number | null }` 强转，说明生成的 `schema.d.ts` 与 UI 消费之间存在类型漂移隐患，应作为契约一致性问题一并收敛。

## 3. 主题一：易变变量处理设计

### 3.1 核心原则

把易变状态按"是否影响身份"划分为三条边界，并固化到类型与流程中，而不是靠散落在各处的注释约定：

1. **稳定身份只由源码属性推导**。跨会话可比、可持久化的标识一律使用 `StableSymbolKey` / `VirtualSymbolId` 之类的稳定类型；进程内计数器 `EntityId` 仅在单次构建生命周期内有效，不得写入快照、缓存键或指纹输入。
2. **运行时关系值可计算但不落指纹**。关系快照中的 `callee_symbol` 保留其运行时值供查询期使用，但在生成指纹与快照持久化时按现有做法置空；该行为应从"每处手写置空"收敛为快照/指纹模块的统一入口，避免新增关系类型时遗漏。
3. **运行期可切换配置必须进指纹但单独成域**。estimator、tokenizer、chunking 配置属于"口径"，其变化应使产物失效，但与源码内容指纹分域计算。沿用 `ChunkingConfig::fingerprint` 的做法：基础配置哈希拼接 estimator 指纹，再由 `pipeline_fingerprint` 统一聚合，缓存键引用聚合结果。

### 3.2 设计要点

**（1）建立易变变量的单一登记处。** 在领域类型层为"运行期口径"定义一个可序列化的指纹来源（estimator 指纹已由 `cce-utils` 提供），所有需要随口径失效的组件统一引用它，而不是各自拼接字符串。目标是让"新增一种口径配置"时，只需在一处登记，即可自动传导到 chunking 指纹、缓存键与热更新进度标记。

**（2）固化指纹的排除清单。** 把 `callee_symbol` 等运行时符号的排除从"调用方记得置空"改为指纹构造器内部统一处理：指纹输入构造时主动剔除易变字段，快照落盘仍保留完整值。这样即使调用方传入带运行时符号的关系，指纹也稳定；同时快照读回后重算指纹能与发布时一致。

**（3）配置校验前置且唯一。** 沿用 HEAD 提交的做法，`validate_fields` 在配置加载与 estimator 装配两处都执行；校验规则（系数有限非负、图像系数为正、tokenizer 字段组合合法）只在一处定义。`Auto` 语义保持"按启发式计价"并在配置注释中明确，避免误导为"按模型解析默认 tokenizer"。

**（4）热更新的失效链路要闭环。** 当运行期切换 tokenizer/系数时，应依次失效：estimator 实例 → `chunking_fingerprint` → chunk 内存缓存键 → 热更新进度标记 → 需要重建的索引批次。任何一环漏接都会复用旧口径产物。建议为这条链路补一个端到端测试：切换 estimator 后，同一文件产生不同的 chunk 缓存键与进度标记，并触发重建。

**（5）纪元与计数只做对齐，不做身份。** `config_version`、`relation_epoch`、`data_epoch`、`events_processed` 是单调进度值，供三端判断"看到的是不是最新一代产物"，不得参与内容指纹或作为持久化主键。

### 3.3 涉及改动面

- `cce-types`：关系快照/指纹构造器统一排除易变字段；明确稳定标识类型的使用约定。
- `cce-config` / `cce-utils`：口径指纹单一登记处；校验规则单一来源。
- `cce-orchestrator`：`chunking_fingerprint`、缓存键、进度标记统一引用口径指纹；hot-update 配置变更操作覆盖 estimator 切换。

## 4. 主题二：运行态声明在三端的展示设计

### 4.1 统一"运行态声明"模型

问题的根源是运行态信息散落在多个响应模型（`ConfigInfoResponse`、各 `*UpdateResponse`、`WatchStatusResponse`、`HealthStatus`），各端各自挑字段呈现，导致覆盖不齐。建议在 API 层定义一个**聚合的运行态声明**（例如 `RuntimeDeclaration`），作为"当前这一刻系统状态"的单一快照，字段至少包含：

- 配置代际：`config_version`、最近一次写入是否 `hot_reload_applied`、是否 `ephemeral` 及其说明。
- watcher 状态：是否 `active`、**运行模式**（文件监听 / 周期扫描降级 / 暂停 / 错误）、监听目录、已处理事件数、启动时间、溢出标记。
- 产物对齐：`relation_epoch`、`data_epoch`。
- 口径标识：当前生效的 estimator 口径摘要（便于解释"为何同一份源码的 token 计数变了"）。
- 关系重建：`rebuilding_projects`（与 health 共用同一来源）。

该声明由服务端聚合，三端读取同一结构，字段语义一致；各端可依自身呈现能力选择展示子集，但**不得出现某字段在内核存在却无任何端可查**的情况。

### 4.2 补齐契约缺口

**（1）API 模型补 `mode` 字段。** 把 `WatchStatusTracker.mode` 暴露到 `WatchStatus`，并带上降级原因（如事件风暴、watcher 启动失败）。这是让降级态在三端可见的前提，也是本主题优先级最高的一项。

**（2）统一 epoch 可见性。** `relation_epoch` / `data_epoch` 已在 API 模型中，但桌面端与 CLI 未呈现。三端都应在 watch 状态区展示这两个值，用于对齐"监听进度"与"图谱/索引版本"。

**（3）消除前端类型漂移。** 前端移除对 `data_epoch` 的 `as unknown as` 强转，确保 `schema.d.ts` 由 API 契约生成并包含全部字段；契约变更后先更新生成物再改 UI，避免二者不同步。

**（4）ephemeral 语义三端一致。** 对"临时生效、未持久化"的更新，三端都应有明确标识（徽标或文字），条件统一取 `ephemeral` 字段，而不是各自硬编码文案。

### 4.3 三端呈现策略

- **Web 前端**：在运行态/配置面板集中展示聚合声明；降级模式用状态点与文案区分；口径摘要放在配置卡片，便于解释 token 计数变化。
- **桌面端**：复用现有状态行与面板结构，补齐 epoch 与运行模式；`config_version` 继续保留在统计行。
- **无头 CLI**：`status` 与 `watch status` 输出聚合声明的关键字段（含模式与 epoch）；JSON 输出结构与 API 声明同构，便于脚本消费；`config info` 补 `config_version`。

三端共用同一套字段命名与枚举取值文案（通过各自的 i18n 目录映射到本地化标签），保证"同一个状态在三端说法一致"。

## 5. 主题三：文件 Watcher 设计

### 5.1 变更分类

watcher 的入口已具备把文件系统事件转换为 `FileEvent` 的能力，并区分出 `ConfigModified`。设计上应把变更明确分为三类，走不同处理路径：

1. **源码/文档文件变更**：进入常规热更新流水线（过滤 → 防抖 → 变更计算 → 处理器 → 提交），驱动向量、BM25、摘要、关系索引的增量更新。
2. **全局配置变更**：如 `config.toml` 变化，经 `ConfigVersionRegistry` 的 content-hash 校验去重后进入配置重载操作；dangerous 段拒绝热更，返回"需重启"声明。
3. **运行期口径配置变更**：tokenizer/系数等变化，除触发配置重载外，必须按主题一的失效链路使缓存与进度标记失效，触发相关批次重建。

### 5.2 抖动抑制与幂等

- 沿用 `ConfigVersion::is_newer_than` 的"内容哈希相同即非真实变更"语义，防止编辑器保存或 `touch` 触发无意义重载。
- 全局防抖继续由 `HotUpdateCoordinator` 统一管理，`WatchConfig` 与 `ModeSwitchConfig` 参数保持单一来源，不在多处重复配置。
- 事件通道满时置位溢出标记，由事件循环转入全量重扫兜底；该标记应写入运行态声明，避免"丢事件但显示正常"。

### 5.3 降级与自愈

- 事件风暴持续超过阈值时降级为 `PeriodicScan`，恢复条件满足后回到文件监听；模式切换与原因写入 `WatchStatusTracker`，并通过主题二的 `mode` 字段暴露到三端。
- 降级期间仍需推进 `relation_epoch` / `data_epoch`，使三端能对齐"扫描到的产物代际"，不因模式变化而丢失进度可见性。

### 5.4 监控范围边界

- 监听目录必须规范化后落在项目根目录内（沿用 `canonicalize` + `starts_with` 校验），网关供给模式拒绝启动监听。
- 扩展名与忽略模式沿用 `WatchConfig` 的单一配置（大小写不敏感、glob 忽略），不新增第二套过滤逻辑。
- 配置文件监控范围明确为"全局配置 + 项目 profile"，避免把运行期生成物（缓存、临时索引）纳入监听造成自激。

## 6. 三者衔接与落地顺序

1. **先收敛语义**：在领域类型层明确稳定/易变边界，统一指纹排除与口径指纹登记（主题一）。
2. **再补契约**：为运行态声明补 `mode` 与降级原因，统一 epoch 与 ephemeral 语义，生成前端 schema（主题二前置）。
3. **再改三端**：Web、桌面、CLI 按统一声明调整展示，消除类型断言与字段缺失（主题二）。
4. **最后强化 watcher**：变更分类、抖动抑制、降级自愈与声明回写（主题三），并用端到端测试串起"口径切换 → watcher 感知 → 缓存失效 → 声明更新 → 三端可见"。

每一步都应保持现有测试通过，并新增针对易变边界与三端契约的测试。

## 7. 验证方式

- **单元测试**：关系指纹对 `callee_symbol` 取值不敏感；estimator/tokenizer 变化改变 chunking 指纹与缓存键；`ConfigVersion` 对相同内容不触发重载；`RuntimeDeclaration` 在降级、溢出、口径切换下字段正确。
- **契约测试**：API 模型与前端 `schema.d.ts` 字段一致，前端不再依赖类型断言；三端对同一枚举取值的本地化标签一致。
- **端到端**：切换 estimator 后三端可见口径变化且产物重建；事件风暴降级为周期扫描后三端显示正确模式；网关供给项目无法启动监听。
- **质量校验**：按项目规范执行 `cargo fmt`、`cargo clippy --all-targets --all-features`，以及前端 `npm run check` 与桌面端独立工作区检查。

## 8. 风险与开放问题

- **声明聚合的读取一致性**：运行态声明由多个来源聚合，需明确是"强一致快照"还是"最终一致视图"；建议以读取时刻的单调纪元为准，允许各来源存在微小时间差，但声明内需标注采样时间。
- **口径摘要的展示粒度**：estimator 指纹是哈希值，直接展示对运维不友好；需决定展示哈希前缀还是可读的系数/tokenizer 描述，二者各有取舍。
- **降级原因的枚举稳定性**：降级原因会随 watcher 演进增加，需约定新增枚举值时三端的缺省展示策略（回退为"未知/降级"而非空白）。
- **动态分发约束**：若聚合声明的读取需要跨多种存储后端，应继续用枚举分发而非 `dyn`，并沿用现有 assembly 层模式；确需 `dyn` 时按 `docs/archive/dynamic.md` 登记。
