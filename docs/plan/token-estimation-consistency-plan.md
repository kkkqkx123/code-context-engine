# Token 估算口径一致性与健壮性修复方案

## 1. 问题清单

基于对 `llm-suite-token` 接入链路的梳理，当前实现存在以下问题：

1. **注入路径绕过已装配 estimator**：术语注入在判断注入后文本是否超出硬上限、回算 `token_count` 时使用 `ChunkUnit::cost` 的默认系数，未使用 `ChunkingConfig` 携带的 estimator。启用真实 tokenizer 或自定义系数后，注入判定与最终硬上限检查口径不一致，可能导致文档管线拒收文件或代码管线截断尾部。
2. **部分校验与统计路径使用默认 estimator**：`enforce_pre_injection_limit` 的告警判定、文档注释质量评估、空 body 降级路径仍使用默认 estimator，与全链路统一口径的目标不一致。
3. **模板开销计量不完整**：无真实 tokenizer 时模板开销固定为 0，但 provider 仍会添加前缀/模板；embedding 分批的 `max_item_tokens`/`max_batch_tokens` 检查未计入模板开销；注入上限与硬上限未扣除模板开销，远端实际输入可能超过模型限制。
4. **配置校验缺失与 `auto` 语义不清**：项目侧复刻了 `TokenEstimationConfig`/`TokenizerSpec`，但未接入 llm-suite 已有的合法性校验，负数/NaN 系数或非法组合可在配置加载与装配阶段静默生效；`TokenizerKind::Auto` 的注释暗示按模型解析默认 tokenizer，实际直接退化为启发式。
5. **指纹与缓存不一致**：`pipeline_fingerprint` 纳入 estimator 指纹，但 `chunking_fingerprint` 与内存 chunk 缓存键未纳入，运行期切换 tokenizer/系数时可能复用旧口径产物。
6. **tokens 预算路径重复编码与二次复杂度**：`cce-text` 的 Tokens 截断/后缀/切分在边界校正循环中反复调用 `estimate_text`，即使启发式口径下表结果本已精确也会重复估算；真实 tokenizer 下每次都是完整编码。切分循环还用字符数重扫整段文本推导下一段起点，分块增多时带来二次复杂度；同时启发式计权逻辑在 `cce-text` 中手工镜像了一份，存在与 llm-suite 漂移的风险。
7. **上游遗留**：`llm-suite-token` 内部存在 ASCII 快路径与混合路径对控制字符处理不一致、HF 编码失败回退使用默认系数、tiktoken 结束偏移逐 token 解码开销高等问题。`crates/infra/llm-suite` 为独立子模块，本次不修改其源码，作为上游后续项记录。

## 2. 修改方案

### 阶段一：估算口径闭环

- 术语注入入口显式接收 estimator，所有 `ChunkUnit` 计价使用 `cost_with`，注入后 `token_count` 同步按该 estimator 回算；全部调用点传入所在 `ChunkingConfig` 的 estimator。
- `enforce_pre_injection_limit` 使用 `ChunkBudget` 自带的 estimator。
- 文档注释质量评估增加可传入 estimator 的入口，模型增强策略判定使用生成器持有的 estimator；保留默认入口供无模型上下文的调用使用。
- 空 body 降级入口接收 estimator，由查询侧传入 embedder 的 estimator。
- 无模型上下文的独立工具（文件折叠 MCP 工具）继续使用默认 estimator，不强行注入项目 estimator。

### 阶段二：模板开销计量与上限一致化

- 模板开销不再依赖是否解析出真实 tokenizer，启发式口径下同样计量固定前缀/模板。
- embedding 分批的单项与批量 token 预算计入每条文本的模板固定开销。
- `ChunkingConfig` 增加扣除模板开销后的内容硬上限，注入上限、硬上限检查与预算体统一使用该内容硬上限，确保 provider 实际输入不超过模型限制。

### 阶段三：配置校验与自动语义

- 为项目侧 `TokenEstimationConfig`/`TokenizerSpec` 实现结构化校验，覆盖系数有限非负、图像像素系数正有限、tokenizer 字段组合合法；接入全局配置校验，并在装配派生 estimator 前再次校验。
- 明确 `Auto` 在当前宿主中的实际语义（未做模型默认映射时按启发式处理），修正配置注释，避免误导。

### 阶段四：指纹与缓存一致化

- `chunking_fingerprint` 纳入 estimator 指纹，使热更新进度标记与重建判定覆盖 tokenizer/系数变化。
- 内存 chunk 缓存键纳入 pipeline 指纹，避免运行期 estimator/配置变化后命中旧缓存。

### 阶段五：tokens 预算路径优化

- 修正前缀与分段切分中 `partition_point` 结果多推进一位的边界误差，使累计表直接给出最后可容纳的边界，减少后续校验步数。
- 切分循环将分段起点的字符索引从重新扫描整段文本改为直接使用已定位的表索引，消除分块数量增长时的二次复杂度；系数估算的浮点分组差异仍由边界校验兜底。
- `cce-text` 的默认 estimator 改为基于 llm-suite 的 `TokenEstimator::default()` 惰性构造，避免硬编码系数与上游默认值漂移；字符权重表仍镜像 llm-suite 启发式规则，待上游暴露表级接口后再收敛。
- 保持启发式与真实 tokenizer 两种口径下的既有预算不变量测试通过。

## 3. 验证方式

- 新增单元测试：注入预算使用传入 estimator、模板开销在无 tokenizer 时非零且分批计入、非法 token 估算配置被拒绝、estimator 变化会改变 chunking/cache 指纹、tokens 截断与切分结果仍满足上限。
- 运行 `cargo fmt`、`cargo clippy --all-targets --all-features` 及受影响 crate 的单元测试。
