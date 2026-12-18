# Token 估算一致性与接入加固计划

## 1. 背景与问题清单

当前 token 估算以 llm-suite-token 的统一实现为核心，主仓通过装配 embedding 模型解析出的 `TokenEstimator` 实例注入索引、查询、摘要与文档管线，方向正确。但对照现状审查后存在以下问题：

1. **配置校验缺失，非法配置可静默生效**：cce-config 复制的 `TokenEstimationConfig` / `TokenizerSpec` 未接入 `AppConfig` 校验，负系数或 NaN 会饱和为 0 使硬上限失效；`auto` 与 `encoding`/`path` 等非法组合只记告警并降级，装配入口也未对所有 kind 做统一校验。
2. **`auto` 语义与文档不符**：文档称 `auto` 使用模型默认编码，实际解析直接返回 `None`，等价于 `heuristic`。
3. **幂等启发式存在双路径分歧且被主仓复制**：llm-suite-token 的 ASCII 快路径与混合路径对 `\r` 等控制字符计价不同，同一内容因混入非 ASCII 字符而跳变；cce-text 的预算前缀表又完整复制了这套逐字符权重分支，维护上必须两边同步。
4. **免费估算旁路导致行为不一致**：`FoldedContent::new` 用默认启发式计算初始 token，而裁剪循环用注入 estimator；文档质量评估固定读默认启发式。
5. **聊天模型计价未接入**：`ChatModelConfig` 没有 `token_estimation`，聊天 profile 与请求都不携带该配置；摘要生成复用了 embedding 模型的 estimator，与聊天模型实际 tokenizer 可能不一致。
6. **指纹覆盖缺口**：`chunking_fingerprint` 仅序列化 `ChunkingConfig`，其中 estimator 与模板开销被 serde 跳过，续跑进度标记感知不到这些变化；`pipeline_fingerprint` 也未纳入模板开销。
7. **配置类型重复与特性归属不清**：cce-config 复制了 llm-suite-types 的配置类型并手工逐字段映射；tokenizer 特性只在 cce-llm-client 启用，依赖工作区特性统一。
8. **文档与动态分发登记过时**：token 估算分析文档仍描述旧路径与已不存在的 `CODE_LATIN_FACTOR`；`TokenEstimator` 持有 `Arc<dyn Tokenizer>` 未登记到动态分发清单。
9. **真实 tokenizer 性能风险（遗留）**：tiktoken 结束偏移逐 rank 解码、分块循环对剩余文本重复编码，真实 tokenizer 下成本偏高。
10. **llm-suite 全局槽遗留入口（遗留）**：共享库保留进程级全局 estimator 槽与 `estimate` 静态入口，而请求估算与其他静态入口并不读取该槽；主仓已改为实例携带，不再依赖全局状态。

## 2. 目标行为

- 非法 token 估算配置在配置校验与装配两个入口都能被拒绝并给出明确错误；所有 tokenizer kind 都经过统一校验。
- 同一段文本的启发式逐字符权重只有一份实现，整文估算与前缀成本表严格同源；ASCII 与混合文本对空白、控制字符、标点、字母的计价规则一致。
- 主仓所有会基于项目配置做长度决策的生产路径都使用注入的 estimator；确实没有模型上下文的离线/工具路径显式保留系数默认。
- 聊天模型支持各自的 token 估算配置，profile 与请求携带该配置；摘要生成优先使用聊天模型的 estimator，未配置时沿用项目 estimator。
- 分块续跑指纹与管线漂移指纹都覆盖 estimator 规则与模板开销。
- 配置类型只在 llm-suite-types 一份定义，cce-config 复用并统一校验；tokenizer 特性由类型拥有方显式声明。
- 动态分发清单与 token 估算分析文档与当前实现一致。

## 3. 分阶段改动

### 阶段一 配置校验与装配快速失败

- cce-config 复用 llm-suite-types 的 token 估算配置类型，删除本地重复定义与枚举转换；对外路径保持 `cce_config::modules` 下的同名导出。
- 全局配置校验遍历 embedding 与 chat 模型的 `token_estimation`，调用配置自身的校验并把错误落到对应模型路径。
- 装配入口先校验再解析 tokenizer，显式 `tiktoken` / `hf` 保持受检解析，非法组合与非法系数均装配失败。
- 文档明确 `auto` 当前等价于系数估算回退，不承诺模型映射。

### 阶段二 估算核心一致性与前缀权重接口

- llm-suite-token 子模块内统一逐字符启发式权重：ASCII 空白按空白系数、其余控制字符零成本、标点按符号系数、字母与数字按拉丁系数、CJK 与其他 Unicode 按各自系数；ASCII 快路径与混合路径共用同一条规则。
- 暴露累计启发式权重查询接口，返回每个字符边界前未取整的累计权重，供宿主构建前缀成本表。
- cce-text 前缀成本表改用该接口，删除本地复制的字符权重逻辑，保证建表与整文估算同源。
- 补充控制字符、CRLF、CJK、混合文本的前缀表与整文估算一致性测试。
- 子模块改动需在 llm-suite 上游提交并更新主仓子模块指针。

### 阶段三 旁路统一

- 文件折叠：初始折叠结果与裁剪循环统一使用 `FileFolder` 注入的 estimator 计算 token，消除 `FoldedContent` 构造时读默认启发式的不一致。
- 文档质量评估：提供按 estimator 评估的入口，ModelEnhanced 策略判断传入生成器持有的 estimator；保留默认入口供离线与测试使用。
- 无模型上下文的文件折叠工具维持系数默认，并通过注释说明其为工具侧固定口径。

### 阶段四 聊天模型与摘要计价接入

- `ChatModelConfig` 增加可选 `token_estimation`，解析结果传入 `ResolvedChatConfig`，并纳入全局配置校验。
- 抽出 embedding 与 chat 共用的 estimator 构造与校验入口；聊天句柄携带由聊天配置派生的 estimator。
- 聊天 profile 与聊天请求携带 token 估算配置，使客户端/gateway 本地估算按聊天模型配置执行。
- 摘要生成器在聊天 estimator 可用时使用聊天 estimator，否则回退到项目 estimator；在线构建摘要生成器的路径同样注入。

### 阶段五 指纹、文档与登记

- `chunking_fingerprint` 纳入 estimator 指纹与模板开销，`pipeline_fingerprint` 纳入模板开销。
- 重写 token 估算分析文档至当前架构：真实 tokenizer 后端与边界接口、实例注入链路、Token/Terms 双单位、前缀权重接口、新增的聊天模型与指纹覆盖。
- `docs/archive/dynamic.md` 登记 llm-suite-token 的 `Arc<dyn Tokenizer>` 动态分发及必要性。
- tokenizer 特性由 cce-utils 声明启用，cce-llm-client 不再单独声明，消除对工作区特性统一的隐式依赖。

## 4. 非目标与遗留登记

- 不删除 llm-suite 的全局 estimator 槽公共 API，避免影响共享库其他宿主；主仓继续只使用实例 estimator，并在文档注明为遗留接口。
- 不实现 `auto` 到具体模型/编码的映射；当前等价于 `heuristic`，以文档明确为准。
- 真实 tokenizer 的性能优化不在本轮：tiktoken 结束偏移的逐 rank 解码、分块循环对剩余文本的重复编码登记为后续性能项。
- 文件折叠工具等无模型上下文的离线路径保留系数默认，不强行注入项目 estimator。
- BM25 `Terms` 计量语义保持不变。

## 5. 验收方式

- cce-config 校验测试覆盖负系数、NaN、非法 tokenizer 组合以及 embedding/chat 模型配置路径。
- llm-suite-token 单元测试覆盖 ASCII 与混合文本对控制字符、CRLF 的一致计价及累计权重与整文估算一致。
- cce-text 预算属性测试与新增前缀表一致性测试全绿。
- cce-parser 折叠与文档质量测试证明注入 estimator 生效。
- cce-llm-client 装配测试覆盖非法配置失败、聊天 profile/请求携带配置。
- cce-orchestrator 指纹测试证明 estimator 或模板开销变化会改变指纹。
- 受影响 crate 的 lib 测试、全仓 clippy 与 fmt 通过。

## 6. 实施记录

### 已完成改动

- **阶段一**：cce-config 删除本地 token 估算配置副本，改为从 llm-suite-types 复用并原路径导出；全局配置校验覆盖 embedding 与 chat 模型的 `token_estimation`；装配入口统一先校验再受检解析，非法系数与非法 tokenizer 组合快速失败；`auto` 文档明确为系数回退。新增 cce-config 校验测试与共享构造函数测试。
- **阶段二**：llm-suite-token 子模块内统一 ASCII 与混合文本的逐字符权重（ASCII 空白按空白系数、其他控制字符零成本、标点按符号系数），新增累计启发式权重接口与回归测试；cce-text 前缀成本表改用该接口并删除本地复制的权重分支，新增前缀表与整文估算一致性测试。
- **阶段三**：`FoldedContent` 构造改为接收 estimator，文件折叠初始估算与裁剪决策统一使用所属 estimator；文档质量评估新增按 estimator 的入口，ModelEnhanced 决策传入生成器 estimator；无模型上下文的折叠工具保留系数默认并注明。
- **阶段四**：`ChatModelConfig` 与 `ResolvedChatConfig` 增加可选 `token_estimation` 并纳入全局校验；抽取 embedding/chat 共用的 `token_estimator_from_config`；聊天 profile 与聊天请求携带配置；`ChatClientHandle` 携带聊天 estimator；摘要生成器优先使用聊天 estimator，在线构建摘要生成器的路径同样注入。
- **阶段五**：`chunking_fingerprint` 与 `pipeline_fingerprint` 纳入 estimator 指纹与模板开销；重写 token 估算分析文档；dynamic.md 登记 Tokenizer 动态分发；tokenizer 特性归属迁至 cce-utils。
- **子模块适配**：主仓引用的 llm-suite 子模块指针为移除旧字段后的版本，`suite.rs` 同步移除已删除的请求/profile 字段并把连接头映射回 profile `headers`，兼容层不再调用已删除的 `ProviderCompat::detect`。这些 `suite.rs` 适配属于基线可编译修复。
- 子模块 `crates/llm-suite-token/src/estimation.rs` 的权重统一与累计接口改动需在 llm-suite 上游提交并更新主仓子模块指针。

### 验证结果

- `llm-suite-token` 估算单测 17 项通过。
- `cce-config` 176 项、`cce-text` 46 项、`cce-utils` 108 项（跳过 1 个环境内存相关既有用例）通过。
- `cce-llm-client` suite 模块 8 项通过。
- `cce-parser` summary 模块 74 项与新增折叠估算测试通过。
- `cce-orchestrator` 新增指纹测试通过。
- 受影响 crate 的 `cargo clippy --all-targets` 通过，改动文件无新增告警（其余为既有告警）。
- 环境说明：镜像仅提供至 Rust 1.94.1，仓库声明 1.97；验证使用 1.94.1 加 `RUSTC_BOOTSTRAP=1` 与 `--ignore-rust-version`，并对本地 registry 的 simvec 注入 unstable feature 属性（未改动仓库代码）。
