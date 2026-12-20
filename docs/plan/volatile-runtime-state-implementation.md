# 易变变量、运行态声明与文件 Watcher 细化修改方案

## 1. 本文定位

本文是 `volatile-runtime-state-design.md` 的落地细化，逐项给出最终决策与精确到文件的修改清单。设计文档中的每一个开放问题在此都必须有唯一结论，不留"待定"。遵循项目规范：文档用简体中文、以自然语言描述、不嵌入完整代码；代码注释用英文且不引用任何方案编号；不引入 `dyn` 分发；任何 `unsafe` 沿用既有登记约束。

经对当前代码库的逐一核查，确认两个此前的推断需要修正，并据此收紧方案：

- 降级模式的真实来源不是 `WatchStatusTracker.mode`（该字段的 `set_mode` 在代码中从未被调用，实际恒为启动时的值），而是 `HotUpdateCoordinator::mode()` 返回的 `HotUpdateMode`。因此可见性改造必须从协调器取值，而不是从 tracker 取值。
- `WatchEvent::to_file_event` 对 `ConfigChanged` 返回空值，配置变更在协调器里另有专门分支处理。统一转换入口的补齐限定在事件类型层，不改动协调器的处理分支。

## 2. 决策点总表

下表是设计文档中所有决策点的最终结论，后续修改严格按此执行。

| 编号 | 决策点 | 最终决策 | 理由 |
| --- | --- | --- | --- |
| D1 | 易变符号的指纹排除位置 | 在领域类型层提供单一方法 `CanonicalRelation::fingerprint_view()` 返回剥离 `callee_symbol` 的视图，快照落盘与两处指纹计算统一调用 | 消除"每处手写置空"的遗漏风险，且不改变落盘内容 |
| D2 | 易变符号是否持久化 | 保留完整值落盘，仅在指纹输入中剥离 | 查询期仍需运行时符号，落盘字段不变 |
| D3 | 口径指纹来源 | 继续以 `cce-utils::token_estimation::estimator_fingerprint` 为唯一来源，`ChunkingConfig::fingerprint` 已接入，不改实现 | 已满足单一登记，只补覆盖测试 |
| D4 | 校验单一来源 | 保持 `TokenEstimationConfig::validate_fields` 与 `TokenizerSpec::validate_fields` 为唯一规则，加载与装配两处复用 | 已落地，无需改动 |
| D5 | 口径切换的失效链路 | 以现有测试为基线，补一条断言：estimator 变化同时改变 `chunking_fingerprint` 与 chunk 缓存键（已有则保留并确认） | 链路已闭环，验证即可 |
| D6 | 运行态声明的载体 | 不新增独立聚合端点；以现有 `WatchStatus` 响应作为运行态声明的单一载体，补齐其字段 | 无消费者，避免端点膨胀；`WatchStatus` 已是三端共识入口 |
| D7 | watch 模式可见性 | 在 API `WatchStatus` 新增 `mode` 字段，服务端从 `HotUpdateCoordinator::mode()` 映射真实值 | tracker 的 mode 不可信，必须用协调器真实状态 |
| D8 | 降级原因是否单独建模 | 不新增 `reason` 字段；`mode=periodic_scan` 本身即表达降级，避免引入无数据源的伪字段 | 协调器没有稳定的降级原因数据源 |
| D9 | 模式枚举取值 | 停止/文件监视/周期扫描/暂停/错误五个取值，序列化为蛇形字符串，带缺省值保证向前兼容 | 与内部 `WatchStatus` 枚举语义一致 |
| D10 | epoch 可见性 | `relation_epoch`、`data_epoch` 三端全部展示，API 已有字段不改 | 直接消费既有字段 |
| D11 | 前端类型漂移 | 删除 `as unknown as` 强转，先在 `schema.d.ts` 补 `mode` 字段再改 UI | 契约生成物先行，消除漂移 |
| D12 | ephemeral 语义 | 三端统一以 `ephemeral` 字段作为临时态判定，文案各自本地化 | 现有 API 已提供字段 |
| D13 | 声明读取一致性 | 最终一致视图：以读取时刻为准，`started_at` 作为采样锚点，不追求跨来源强一致快照 | 主动轮询本身即快照语义，强一致代价过高 |
| D14 | 口径摘要展示粒度 | 三端不展示 estimator 指纹哈希；仅展示可读的 tokenizer 名称与生效状态，哈希继续只作内部指纹 | 哈希对运维不友好，且无现成可读摘要数据源 |
| D15 | 降级枚举新增值的鲁棒性 | 三端对未知取值回退为本地化的"未知/降级"文案，不出现空白 | 枚举会随 watcher 演进增加 |
| D16 | 配置变更转换入口 | 在 `WatchEvent::to_file_event` 补齐 `ConfigChanged` 到 `config_modified` 的映射，不改协调器专门分支 | 统一转换入口，便于测试 |
| D17 | 溢出标记可见性 | 本期不新增 API 字段；溢出仍由全量重扫兜底处理，模式可见性由 D7 覆盖 | 暴露溢出需改协调器公共接口，收益有限，列为后续 |
| D18 | 动态分发 | 全部使用枚举与确定类型，不引入 `dyn`，无需登记 `dynamic.md` | 沿用既有 assembly 层模式 |
| D19 | 全局配置版本展示 | `ConfigInfoResponse` 新增 `config_version` 字段，由 `Settings::global_version()` 填充，CLI 展示 | 让 `config info` 具备代际可见性 |
| D20 | 配置重载的 dangerous 段 | 保持现有拒绝语义，重载声明沿用 `hot_reload_applied` 表达 | 无需改动 |

## 3. 修改清单

### 3.1 主题一：易变变量处理

- `crates/core/cce-types/src/types/relation/canonical.rs`
  - 为 `CanonicalRelation` 增加 `fingerprint_view()` 方法：返回剥离 `callee_symbol` 的克隆视图，注释说明其目的是排除构建路径间的易变运行时符号。
  - `fingerprint_from_components` 改为调用该方法，移除内联的置空循环。
  - 新增单测：携带不同 `callee_symbol` 的两组等价关系，经 `fingerprint_view` 后内容一致，且 `fingerprint_from_components` 结果相同；原始关系的 `callee_symbol` 不被修改。
- `crates/core/cce-types/src/types/relation/snapshot_artifact.rs`
  - `push_relation` 中生成指纹的逻辑改用 `fingerprint_view()`，保证与查询侧同源；落盘仍写完整关系。
- `crates/app/cce-orchestrator/src/index/file_processor.rs`
  - 确认 `estimator_change_invalidates_chunking_fingerprint_and_cache_key` 测试覆盖 estimator 变化同时改变指纹与缓存键；若已存在则保留并在方案验证中引用。

### 3.2 主题二：运行态声明三端展示

- `crates/app/cce-api/src/models/watch.rs`
  - 新增字符串枚举 `WatchMode`（`stopped`/`file_watch`/`periodic_scan`/`paused`/`error`），带 `ToSchema` 与 `Default`（`stopped`）。
  - `WatchStatus` 新增 `mode: WatchMode`，带 `#[serde(default)]`，放在 `active` 之后。
- `crates/app/cce-server-shared/src/services/watch.rs`
  - `watch_status` 中优先从 `HotUpdateCoordinator::mode()` 取真实模式并映射为 `WatchMode`；协调器不可用时按 `tracker.active` 回退（`file_watch` 或 `stopped`）。`active` 继续沿用 tracker 的启动/停止语义，不因降级改变。
- `crates/app/cce-api/src/models/config.rs`
  - `ConfigInfoResponse` 新增 `config_version: u64`。
- `crates/app/cce-server/src/api/handlers/config.rs`
  - `handle_config_info` 用 `Settings::global_version()` 填充 `config_version`，未初始化时为 0。
- `frontend/src/lib/api/schema.d.ts`
  - `WatchStatus` 新增 `mode` 字段；`ConfigInfoResponse` 新增 `config_version` 字段。
- `frontend/src/routes/watch/+page.svelte`
  - 展示运行模式徽标，降级态用告警色；删除 `data_epoch` 的 `as unknown as` 强转，直接使用类型化字段。
- `frontend/src/lib/i18n/en.json`、`frontend/src/lib/i18n/zh.json`
  - 新增 `watch.modeLabel` 与五个模式取值文案，`watch.modeUnknown` 作为未知取值回退。
- `crates/app/cce-desktop/src/views/watch_view.rs`
  - 状态区新增运行模式、`relation_epoch`、`data_epoch` 三行；未知模式回退本地化文案。
- `crates/app/cce-desktop/messages/en.json`、`crates/app/cce-desktop/messages/zh.json`
  - 新增对应 watch 模式与 epoch 消息键。
- `crates/app/cce-cli/src/commands/watch.rs`
  - `watch status` 输出新增 `Mode`、`Relation epoch`、`Data epoch` 三项。
- `crates/app/cce-cli/src/commands/config.rs`
  - `config info` 输出新增 `Config version`。

### 3.3 主题三：文件 Watcher

- `crates/app/cce-orchestrator/src/hot_update/watcher/event.rs`
  - `WatchEvent::to_file_event` 补齐 `ConfigChanged(path)` 到 `FileEvent::config_modified(path)` 的映射。
  - 新增单测：配置变更事件经统一入口转换为 `ConfigModified` 类型的 `FileEvent`，路径一致。
- 降级可见性由主题二的 `mode` 字段实现；抖动抑制与监控范围边界沿用现有实现，不改代码，仅在验证中确认既有测试通过。

## 4. 顺序与依赖

1. 先做领域类型层（主题一），保证指纹语义收敛且不影响上层接口。
2. 再做 API 契约（主题二的 `cce-api` 与 `cce-server`），这是三端修改的前置。
3. 然后并行推进三端 UI 与 CLI 展示。
4. 最后做 watcher 事件转换入口（主题三），与模式可见性形成闭环。

每步完成后执行对应 crate 的检查，避免错误累积。

## 5. 验证方式

- 领域类型单测：易变符号不影响指纹且不污染原始对象。
- watcher 单测：配置变更事件统一转换为 `ConfigModified`。
- 既有测试：`estimator_change_invalidates_chunking_fingerprint_and_cache_key`、`ConfigVersion` 同内容不重载、关系指纹与快照指纹一致性。
- 编译与格式：`cargo fmt`、`cargo check` 覆盖受影响 crate；前端与桌面端按各自工作区执行类型检查与格式检查。
- 三端契约：`schema.d.ts` 与 API 模型字段一致，无类型断言残留。
