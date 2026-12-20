# File Watch 与 Fingerprint 任务清单

## 说明

本清单把 `docs/analysis/file-watch-fingerprint-analysis.md` §5.2 的待商榷项转为可执行任务，供 `docs/plan/file-watch-fingerprint-clarity-plan.md` 分阶段编排。任务编号只在本清单与方案中作为引用锚点，不写入代码注释（遵循 `AGENTS.md` 文档引用规则）。

任务按来源问题编号：C1 术语一致性、C2 渲染指纹 schema、C3 全扫常量单一来源、C4/C5 文档时效性。

## 任务总览

| 任务 | 来源 | 目标 | 阶段 | 优先级 | 状态 |
| --- | --- | --- | --- | --- | --- |
| T1 | C1 | 建立 fingerprint 四层语义术语表并落到设计文档 | 一 | 中 | 待办 |
| T2 | C1 | 在关键类型/函数文档注释补充"本处 fingerprint 语义"一句说明 | 一 | 中 | 待办 |
| T3 | C4 | 归档旧缓存方案文档，标注现行事实源为 SQLite | 一 | 低 | 待办 |
| T4 | C5 | 补一份 watch/hash 判定口径说明，解释本地与 gateway cadence 差异 | 一 | 低 | 待办 |
| T5 | C2 | 为渲染指纹引入显式 schema 版本锚点并覆盖漂移测试 | 二 | 中 | 待办 |
| T6 | C3 | 收敛全扫节奏常量为单一配置来源 | 三 | 中 | 待办 |
| T7 | C2/C3/C4 | 全链路验证与质量校验 | 四 | 高 | 待办 |

## 任务详情

### T1 · 建立 fingerprint 四层语义术语表（阶段一）

- **来源**：C1。`fingerprint` 同时指文件指纹、内容 hash、渲染指纹、符号指纹 scope，无统一术语入口。
- **交付**：在 `docs/architecture` 或分析文档内维护一张术语表，逐层列明载体、构成、用途、稳定性要求，并给出"遇到某段代码时如何判断属于哪一层"的判据。
- **验收**：术语表覆盖 `scan.rs:83`、`cce-ingest-transfer/src/lib.rs:9,42,66`、`cce-export/src/fingerprint.rs:43`、`relation_support.rs:21` 四处；每一层有唯一判定对象描述。
- **风险**：无行为变更，风险低。注意术语表是活文档，后续新增指纹语义需同步登记。

### T2 · 补充关键类型的语义注释（阶段一）

- **来源**：C1。
- **交付**：在 `BaselineFingerprint`、`render_fingerprint`、`stable_symbol_fingerprint` 等定义处的英文文档注释中，用一句话点明本处 fingerprint 属于哪一层、判定对象是什么。注释只描述代码意图，不引用方案编号或阶段标识（遵循 `AGENTS.md`）。
- **验收**：涉及文件 `scan.rs`、`cce-export/src/fingerprint.rs`、`relation_support.rs`；注释为英文、无 scheme/plan 编号。
- **风险**：纯注释变更，风险低。

### T3 · 归档旧缓存方案文档（阶段一）

- **来源**：C4。`docs/storage/cache-refactor.md` 描述"三层缓存冗余"旧现状，与当前"SQLite 为唯一事实源"实现不符。
- **交付**：将该文档移入 `docs/archive` 或在文首加醒目归档声明，注明其描述为历史方案、现行实现以 `change_detector.rs:5` 的单一事实源为准，并指向 `docs/app/orchestrator/hot_update/architecture.md`。
- **验收**：读者不会把旧文档误认为现状；归档路径在 `docs/archive` 下（该目录已用于 `unsafe.md`/`dynamic.md` 登记）。
- **风险**：文档移动可能影响外部链接，优先选择文首归档声明 + 保留原路径的稳妥做法。

### T4 · 补 watch/hash 判定口径说明（阶段一）

- **来源**：C5。本地 cadence（10 次扫描）与 gateway cadence（60 轮/300s）不同但缺少解释。
- **交付**：在热更新或 gateway 文档中增补一节，说明两套 cadence 的取值依据、为何不同（本地事件密集 vs 远程轮询开销），以及"全扫是 mtime 粒度兜底"的共同不变量。
- **验收**：说明引用 `change_detector.rs:24`、`watch.rs:21-36`；明确两者共享 `fingerprints_match` 判定语义。
- **风险**：纯文档，风险低。

### T5 · 渲染指纹显式 schema 版本锚点（阶段二）

- **来源**：C2。`render_fingerprint` 用 `0xff` 拼接字段（`fingerprint.rs:60`），字段增删/重排靠顺序隐式约束，无显式版本。
- **交付**：在 `render_fingerprint` 的输入字节流最前面加入一个显式的 schema 版本标记（常量），使配置结构演进时旧指纹必然失配、触发重导出，而不是意外碰撞。保留"缺指纹/漂移一律重导出"的保守策略。
- **验收**：`fingerprint.rs` 现有 `render_fingerprint_changes_with_any_input` 测试通过；新增断言证明 schema 版本标记变化会改变指纹；`should_skip_export` 对旧指纹返回不跳过。
- **风险**：中。指纹定义改变会使已持久化的旧指纹全部失配，触发一次全量重导出——符合项目"无向后兼容负担"规范，但需在发布说明中提示一次性重建成本。

### T6 · 收敛全扫节奏常量为单一配置来源（阶段三）

- **来源**：C3。三处 cadence 各自定义。
- **交付**：评估把 `FULL_SCAN_INTERVAL`（本地）、`FULL_SCAN_EVERY_POLLS`/`FULL_SCAN_INTERVAL`（gateway）、`ModeSwitchConfig` 的扫描间隔收敛为单一配置结构或至少单一文档来源的可行性。**注意**：本地 watcher 与 gateway 属不同 crate、不同部署形态，强耦合配置可能不划算；若判定不宜合并代码，则以"单一配置文档 + 各处注释互相引用"作为降级交付。
- **验收**：调参时只需改一处或有明确清单列出全部位置；`docs/app/orchestrator/hot_update/architecture.md` 与 gateway 文档交叉引用一致。
- **风险**：中。跨 crate 配置耦合需评估依赖方向，优先选择文档级收敛，避免为"单一来源"引入反向依赖。

### T7 · 全链路验证与质量校验（阶段四）

- **来源**：C2/C3/C4 的回归保障。
- **交付**：按 `AGENTS.md` 执行质量校验，并补充针对指纹语义的单元测试。
- **验收**：
  - `cargo fmt` 通过；
  - `cargo clippy --all-targets --all-features` 无新增告警；
  - 文件指纹在无 hash 时正确回退 size+mtime（`cce-ingest-transfer/src/lib.rs` 现有测试通过）；
  - 渲染指纹漂移/版本变化触发重导出；
  - 全扫兜底在 mtime 粒度场景能检出同 size 二次修改；
  - 既有 `docs/plan/volatile-runtime-state-*` 方案相关测试不回归。
- **风险**：低（验证类任务）。若 clippy 暴露存量告警，只处理本次改动引入的部分，不扩大范围。

## 任务依赖

```
T1 ─┬─> T2        （术语表先于注释补充）
    │
T3、T4              （文档类，可并行，无依赖）

T5 ─────────────> T7   （schema 版本改动后需回归验证）
T6 ─────────────> T7   （常量收敛后需回归验证）

T1/T2/T3/T4 属阶段一，均可在阶段二前独立完成。
```

## 状态说明

- 全部任务当前为"待办"，按方案阶段推进时更新状态。
- T5 涉及已持久化指纹的一次性失配重建，需在实施前与发布计划对齐。
- 本文只跟踪由本次分析新发现的问题；`volatile-runtime-state-*` 方案中已列出的任务不在本清单重复登记。
