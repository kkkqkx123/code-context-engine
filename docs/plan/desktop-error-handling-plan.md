# 桌面端（gpui）错误处理整改任务清单与方案

## 背景

前端错误处理已具备「传输层 → 归一化层 → 状态层 → 展示层」四层结构与统一结构化错误模型，并在后续整改中修复了可重试语义、分层解耦与并发竞态等问题。桌面端（`crates/app/cce-desktop`，基于 gpui-kit）的错误处理方向一致，但落地不完整，复核中发现若干与前端已解决项同构的缺口：

- 变更类操作（创建 / 删除 / 索引 / 保存 / 重载）失败时，错误被写入「列表」或「配置」数据槽，覆盖已加载数据，且「操作失败」与「数据加载失败」语义混淆。
- 面板加载缺少请求序号守卫，连续触发时旧响应可能覆盖新响应，形成竞态。
- 失败信息模型 `Failure` 仅承载分类键、原始传输细节与候选实体，丢弃了后端错误码、修复提示、字段定位与可重试性，展示层因此无法呈现这些可操作信息。
- 未认证（401）与无权限（403）共用同一分类，损失了区分度。

本文件给出后续整改的任务清单、修改方案、涉及文件与验证方式，作为实施依据。所有改动沿用既有 `ClientError`（`crates/app/cce-client`）与 `Failure` / `Load` 错误链路，不引入平行的错误体系。

## 任务清单

### 任务一：修复变更类操作的错误出口错位

- **问题**：`projects_view` 中创建、删除、索引、保存基础信息、重载配置等变更命令失败时，错误被写入 `projects` 或 `config` 数据槽（`Load::Failed`），把已加载的列表 / 配置整体替换为失败块，且无法区分「这是一次操作失败」还是「这次加载失败」。
- **方案**：变更命令的失败出口改为操作回执（`outcome` 记录分类键）并推送一条失败 Toast，不再覆盖数据槽；数据槽只由真正的加载动作（列表加载、配置加载）写入失败。已加载数据在一次操作失败后保持不变，用户可据回执决定是否重试。
- **涉及文件**：`crates/app/cce-desktop/src/views/projects_view.rs`。
- **验证**：代码复核；确认变更命令的 `Err` 分支不再给 `projects` / `config` 赋 `Load::Failed`。

### 任务二：为面板加载添加请求序号守卫

- **问题**：健康面板与项目列表的加载在异步回调中无条件写回结果。用户连续点击，或手动触发与定时刷新并发时，后到的旧响应可能覆盖先到的新响应。
- **方案**：为视图引入单调递增的请求序号。每次发起加载时递增并记录本次序号；异步回调写回前比对序号，过期响应直接丢弃，不写状态。健康面板与项目列表各持独立序号，互不干扰。
- **涉及文件**：`crates/app/cce-desktop/src/views/health_view.rs`，`crates/app/cce-desktop/src/views/projects_view.rs`。
- **验证**：代码复核；确认写回前存在序号比对分支。

### 任务三：扩展失败信息模型，承载错误码 / 提示 / 字段 / 可重试性

- **问题**：`Failure` 只保留分类键、原始传输细节与候选实体。`ClientError` 已携带后端错误码、修复提示、字段定位与可重试判定，但在构造 `Failure` 时被丢弃，展示层无从呈现。
- **方案**：为 `Failure` 增加错误码、修复提示、字段、可重试性四个字段；`from_error` 从 `ClientError` 既有访问器（`code()`、`hint()`、`field()`、`is_retryable()`）填充。为 `Failure` 提供 `Default`，使既有以字面量构造「本地校验失败」（仅分类键 + 空细节）的调用点可统一以默认值补齐新字段而不改变语义。
- **附带**：将未认证与无权限拆分为不同分类——`ClientError::Unauthorized` 携带 `status`，`from_error` 据状态把 403 映射为无权限分类、其余映射为未认证分类，并在消息目录新增对应键。
- **涉及文件**：`crates/app/cce-desktop/src/services/request.rs`，`crates/app/cce-desktop/messages/en.json`，`crates/app/cce-desktop/messages/zh.json`，以及所有以字面量构造 `Failure` 的视图与服务文件（补齐默认字段）。
- **验证**：代码复核；确认 `Failure` 新字段均被填充、字面量构造点统一使用默认值。

### 任务四：丰富失败展示与可重试提示

- **问题**：`failure_block` 只展示分类键、原始传输细节与候选实体，未展示后端错误码、修复提示与字段；对可重试的瞬时故障也没有任何提示，用户无法判断是否值得重试。
- **方案**：`failure_block` 在分类键之下补充展示后端错误码、修复提示、字段定位；当失败可重试时追加一行本地化瞬时故障提示。原始传输细节仍保留原文以便报告定位。真正的重试仍由用户重新触发对应面板动作（展示层不内嵌重试回调，避免跨视图耦合）。
- **涉及文件**：`crates/app/cce-desktop/src/components/notice.rs`。
- **验证**：代码复核。

### 任务五：补充错误处理单元测试

- **问题**：`Failure` 分类与载荷已有部分测试，但新增的 403 分类、错误码 / 提示 / 字段携带、可重试性传递缺少覆盖。
- **方案**：在 `request.rs` 现有测试模块补充用例，覆盖无权限分类、错误码 / 提示 / 字段从 `ClientError` 传递到 `Failure`、以及可重试判定传递。
- **涉及文件**：`crates/app/cce-desktop/src/services/request.rs`。
- **验证**：具备 Rust 工具链时运行 `cargo test -p cce-desktop`。

### 任务六：同步错误处理说明

- **问题**：缺少对桌面端错误处理分层与本次整改的成文说明。
- **方案**：以本文件作为桌面端错误处理的整改依据与现状说明；实施后错误链路为「`ClientError`（客户端分类）→ `Failure`（面板分类 + 诊断信息）→ `Load` 状态机 → `failure_block` / Toast 展示」。
- **涉及文件**：本文件。
- **验证**：文档复核。

## 实施顺序

按任务一至任务五依次实施。全部完成后在 Rust nightly 工具链下完成编译与单元测试验证（见文末「验证结果」），并基于工作区 git 变更生成补丁文件，便于应用到其它仓库副本。

## 备注

- 代码与注释统一使用英文；文档使用简体中文（遵循 `AGENTS.md`）。代码注释只描述意图，不引用任务编号。
- 不引入新的平行错误体系，全部改动沿用既有 `ClientError` / `Failure` / `Load` 链路。
- 展示层不内嵌重试回调：可重试失败以提示行呈现，重试由用户重放对应面板动作完成。

## 验证结果

- 工具链：Rust nightly（rustc 1.103.0-nightly，aarch64-unknown-linux-gnu），crates.io 走镜像拉取。
- 编译：`cargo check --manifest-path crates/app/cce-desktop/Cargo.toml` 通过。
- 单元测试：与本次改动相关的 `services::request`（8 个）与 `i18n`（5 个）用例全部通过，含新增的错误码 / 提示 / 字段传递、401 与 403 分类、可重试性传递，以及中英消息目录键平齐校验。
- 既有缺陷修复：`graph::model::tests::edge_attenuation_combines_conditional_and_external` 原为基线失败用例。经分析，`GraphEdge::confidence` 取值仅为 `extracted` / `inferred` / `heuristic`，是否指向项目外由独立的 `is_external` 承载；`edge_attenuation` 对 external 的衰减与 confidence 无关（×0.6），并与 cfg 的 ×0.45 相乘。实现符合契约与文档，原测试把非法值 `external` 当作 confidence 且期望 1.0 属错误断言。已修正该测试并补充 cfg×external 组合用例，全量测试 130 通过 / 0 失败 / 1 忽略。
- 静态检视：`cargo clippy --manifest-path crates/app/cce-desktop/Cargo.toml --all-targets` 通过（0 告警）；顺带修复既有 `ChainFilter` 手写 `Default` 可派生告警（改为派生，语义等价）。
- 环境适配（不属于代码改动）：验证容器缺少 fontconfig / freetype / xkbcommon 的 pkg-config 描述及 `libxkbcommon-x11`，通过补齐 `.pc` 文件、`lib*.so` 软链与桩库完成链接。
