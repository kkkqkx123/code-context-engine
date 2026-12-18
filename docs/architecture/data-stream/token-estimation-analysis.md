# Token 估算分析文档

## 概述

Token 估算用于为无法直接调用远端 LLM tokenizer 的场景提供本地计数口径：控制分块大小、管理 Embedding 批处理、约束摘要与注解长度、执行死信截断，以及聊天请求的本地用量估算。核心实现统一收敛在 llm-suite-token 子模块，主仓只做配置、装配与注入，不再维护第二套系数逻辑。

## 估算核心

### 系数启发式

`TokenEstimator` 的默认规则按字符类别计价：

| 字符类别 | 默认权重 |
|----------|----------|
| CJK 字符 | 1.0 |
| ASCII 字母与数字 | 0.25 |
| ASCII 标点与符号 | 1.0 |
| ASCII 空白（含换行、制表、`\r`） | 0.2 |
| 其他 ASCII 控制字符 | 0 |
| 其他 Unicode（emoji 等） | 1.0 |

ASCII 快路径与混合文本路径共用同一套逐字符规则，控制字符与 CRLF 在两条路径下结果一致。整文估算对累计权重统一取整。

### 真实 tokenizer

配置可显式选择 `tiktoken`（o200k/cl100k/p50k/r50k 编码）或 `hf`（本地 tokenizer 文件），`auto` 与 `heuristic` 当前都回退到系数估算。存在真实 tokenizer 时优先使用其编码计数：

- `encode_len` 返回文本 token 数。
- `encode_token_ends` 返回每个 token 结束的字节偏移，支持按 token 边界精确切分；后端无法提供时回退到系数逐字符累计。
- tokenizer 解析带缓存；显式配置且无法解析时在装配阶段快速失败，不会静默降级。

### 前缀权重接口

estimator 暴露累计启发式权重查询，返回每个字符边界前未取整的累计权重。cce-text 的预算前缀表直接使用该接口，表末取整结果与整文估算严格一致，不再复制逐字符权重分支。

### 分割点

`find_split_point` 在限制内优先使用真实 token 边界；无 tokenizer 时按系数累计，并尽量停在换行或空格等安全位置。

## 配置与装配

- 配置类型只在 llm-suite-types 定义一份，cce-config 直接复用并按配置路径导出；embedding 与 chat 模型都可配置可选的 `token_estimation`。
- 全局配置校验与装配入口都会调用配置校验：负系数、非有限值、非法 tokenizer 组合（例如 `auto` 搭配 `encoding` 或 `path`）都会被拒绝。
- `token_estimator_from_config` 是 embedding 与 chat 共用的装配入口：先校验，再对显式 `tiktoken`/`hf` 做受检解析，最后构造实例 estimator；未配置时返回系数默认实例。
- 实例 estimator 随模型句柄与配置实例传递，不依赖进程级全局状态，多项目多模型共存时互不污染。
- tokenizer 特性（tiktoken 与 hf 后端）由 cce-utils 显式声明，作为 estimator 类型的拥有方保证任意依赖链都能解析配置。

### 注入链路

- **Embedding 索引**：embedder 装配时解析 estimator 并测量 provider 模板固定开销；`IndexOrchestrator::with_embedder` 把二者注入分块配置、文件处理器、文档管线、摘要生成器与死信截断。
- **查询侧**：`CachedEmbedder` 透传 estimator；关系注解、结果补全与聚合裁剪统一使用同一实例。
- **文档管线**：各格式管线持有 estimator 计算分组与分块 token 数。
- **摘要生成**：优先使用聊天模型配置派生的 estimator；未配置聊天 estimator 时回退到项目（embedding）estimator。
- **聊天请求**：聊天 profile 与请求携带模型的 `token_estimation`，使网关与客户端本地估算按聊天模型配置执行。
- **Embedding 批处理**：按 `max_item_tokens` 与 `max_batch_tokens` 用实例 estimator 切批。
- **文件折叠**：折叠结果与裁剪循环统一使用所属 `FileFolder` 的 estimator；无模型上下文的文件折叠工具固定使用系数默认并保持内部一致。

## 双计量单位

分块预算区分 `Tokens` 与 `Terms`：embedding 路径按 estimator 计 token；BM25 路径按关键词分词器的实际 position 数计词项，完全不依赖 token estimator。两类预算在预算结构层统一做截断与合并，但计价口径互不混用。

## 指纹与漂移

- `estimator_fingerprint` 覆盖全部系数位模式、固定开销与 tokenizer 身份。
- `chunking_fingerprint`（续跑进度标记）与 `pipeline_fingerprint`（项目漂移检测）都纳入 estimator 指纹与模板开销；tokenizer、系数或 provider 模板变化都会触发重新分块。
- estimator 与模板开销在配置结构中不参与常规序列化，由指纹与运行时注入单独传递。

## 遗留接口与已知限制

- llm-suite-token 仍保留进程级全局 estimator 槽与静态 `estimate` 入口作为共享库遗留接口；主仓只使用实例 estimator，不再安装或读取全局槽。
- `auto` 到具体模型/编码的映射尚未实现，当前等价于 `heuristic`。
- 真实 tokenizer 的成本偏高：tiktoken 结束偏移需逐 rank 解码，分块循环对剩余文本重复编码；后续可按文本生命周期复用编码结果。
- `cce_utils::estimate_tokens` 固定使用系数默认，仅面向离线与无模型上下文的工具路径。

## 关键文件

| 模块 | 位置 |
|------|------|
| 估算核心、系数与 tokenizer 后端 | `crates/infra/llm-suite/crates/llm-suite-token/src/` |
| 配置类型与校验 | `crates/infra/llm-suite/crates/llm-suite-types/src/llm/token_estimation.rs` |
| 配置导出与全局校验 | `crates/core/cce-config/src/modules/llm_models.rs`、`global.rs` |
| 装配与共享构造入口 | `crates/infra/cce-llm-client/src/suite.rs`、`services/embedding/handler.rs`、`factory.rs` |
| 预算与前缀成本表 | `crates/core/cce-text/src/budget.rs` |
| 索引与查询注入 | `crates/app/cce-orchestrator/src/index/`、`query/` |
| 指纹 | `crates/core/cce-utils/src/token_estimation.rs`、`crates/app/cce-orchestrator/src/index/file_processor.rs` |
