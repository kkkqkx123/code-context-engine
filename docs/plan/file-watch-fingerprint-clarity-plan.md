# File Watch 与 Fingerprint 语义收敛分阶段修改方案

## 1. 本文定位与边界

本文承接 `docs/analysis/file-watch-fingerprint-analysis.md` 的结论，把其 §5.2 列出的可维护性问题按阶段落地。遵循 `AGENTS.md`：正文用简体中文、代码标识保留英文、自然语言描述为主、不嵌入完整代码、代码注释用英文且不引用方案编号或阶段标识、无向后兼容负担、最小化 `dyn`、不安全用法沿用登记约束。

**与既有规划的分工**：`docs/plan/volatile-runtime-state-design.md` 及 implementation 文档已经处理"文件 watcher 的变更分类、抖动抑制、降级自愈"与"运行态声明三端可见性"。本文**不重复**这些内容，只处理它们未覆盖的部分：

- fingerprint 四层语义的统一术语与注释（本文阶段一）；
- 渲染指纹 schema 版本锚点（本文阶段二，既有方案仅涉及 estimator 口径指纹与 `callee_symbol` 排除，未触及导出指纹的输入契约）；
- 全扫节奏常量的单一来源（本文阶段三，既有方案的 `WatchConfig`/`ModeSwitchConfig` 单一来源原则可复用，但未覆盖本地 ChangeDetector 与 gateway 两处 cadence）；
- 旧缓存文档的归档与口径说明（本文阶段一）。

若后续发现本文任务与既有方案交叉，以既有方案的既定决策为准，本文同步更新引用。

## 2. 现状基线

| 问题 | 现状 | 证据 |
| --- | --- | --- |
| 术语歧义 | `fingerprint` 指四类对象，无统一术语表 | `scan.rs:83`、`cce-ingest-transfer/src/lib.rs:9,42,66`、`cce-export/src/fingerprint.rs:43`、`relation_support.rs:21` |
| 渲染指纹无版本锚点 | 用 `0xff` 拼接字段，靠顺序隐式约束 | `cce-export/src/fingerprint.rs:43-71` |
| 全扫常量分散 | 本地 10 次、gateway 60 轮/300s、mode switch 独立配置 | `change_detector.rs:24`、`watch.rs:21-36`、`mode_switch.rs:31` |
| 旧文档误导 | cache-refactor 描述旧三层缓存，与现状不符 | `docs/storage/cache-refactor.md` |
| cadence 差异无解释 | 本地与 gateway 取值不同但缺说明 | 同上两处 |

不变量（任何阶段不得破坏，见分析文档 §4）：判定与唤醒解耦、复用不参与判定、失败不推进基线。

## 3. 阶段一：术语与文档收敛（零行为变更）

**目标**：消除术语歧义与文档误导，不改动任何运行时行为。

**任务**（对应清单 T1–T4）：

1. 建立 fingerprint 四层语义术语表，落到 `docs/architecture` 或分析文档，逐层列明载体、构成、用途、稳定性要求，并给出判据。
2. 在 `BaselineFingerprint`、`render_fingerprint`、`stable_symbol_fingerprint` 等定义处的英文文档注释中，用一句话点明本处指纹属于哪一层、判定对象是什么。注释只描述代码意图，不引用方案编号或阶段标识。
3. 归档 `docs/storage/cache-refactor.md`：优先在文首加醒目归档声明并指向现行事实源 `change_detector.rs:5` 与 `docs/app/orchestrator/hot_update/architecture.md`，保留原路径避免断链。
4. 增补一节 watch/hash 判定口径说明，解释本地 10 次与 gateway 60 轮/300s 的取值依据与共同兜底不变量。

**改动面**：仅 `docs/**` 与少量英文文档注释；无逻辑代码改动。

**验收**：术语表覆盖四处关键定义；归档声明可见；cadence 说明引用了对应 `path:line`；`cargo fmt` 与 `cargo clippy` 无变化（纯文档）。

**风险**：低。唯一注意是术语表为活文档，后续新增指纹语义需同步登记。

## 4. 阶段二：渲染指纹 schema 版本锚点

**目标**：让配置结构演进时旧渲染指纹必然失配、触发保守重导出，杜绝隐式拼接顺序带来的碰撞风险。

**任务**（对应清单 T5）：

1. 在 `cce-export/src/fingerprint.rs` 的 `render_fingerprint` 输入字节流最前面加入显式 schema 版本标记（一个集中定义的常量），与各输入一同参与 SHA-256。
2. 保留"缺指纹或任一输入漂移即重导出"的保守策略，`should_skip_export`（`export_fingerprint.rs:70`）逻辑不变。
3. 补测试：证明 schema 版本标记变化会改变指纹；证明旧指纹不会被跳过。

**改动面**：`cce-export/src/fingerprint.rs`；必要时 `crates/app/cce-orchestrator/src/export/export_fingerprint.rs` 的测试。不触碰 estimator 口径指纹与关系符号指纹（它们各有独立失效路径）。

**验收**：现有 `render_fingerprint_changes_with_any_input` 测试通过；新增版本标记测试通过；`should_skip_export` 对旧指纹返回不跳过。

**风险**：中。指纹定义改变会使已持久化的旧指纹一次性全部失配，触发一次全量重导出。符合"无向后兼容负担"规范，但需在发布说明中提示一次性重建成本，并确认恢复流程的 checkpoint 不会因全量重导出而卡住。

## 5. 阶段三：全扫节奏常量收敛

**目标**：降低多处 cadence 参数的同步成本，明确单一来源。

**任务**（对应清单 T6）：

1. 评估把本地 `FULL_SCAN_INTERVAL`、gateway `FULL_SCAN_EVERY_POLLS`/`FULL_SCAN_INTERVAL`、`ModeSwitchConfig` 扫描间隔收敛为单一配置结构的可行性。
2. 关键约束：本地 watcher（`cce-orchestrator`）与 gateway（`cce-gateway`）是不同 crate、不同部署形态，强行共享配置对象可能引入反向依赖、得不偿失。若判定不宜合并代码，采用降级交付——单一配置文档 + 各处注释互相引用，列出全部调参位置清单。
3. 在 `docs/app/orchestrator/hot_update/architecture.md` 与 gateway 文档中交叉引用，说明两者取值不同的合理性。

**改动面**：视评估结果，可能是一处共享常量定义，或纯文档 + 注释；优先选后者。

**验收**：调参只需改一处，或有明确完整的位置清单；两份文档交叉引用一致；既有测试不回归。

**风险**：中。跨 crate 配置耦合需谨慎评估依赖方向，避免为"单一来源"制造新的架构负担。此阶段可独立延后，不阻塞阶段二。

## 6. 阶段四：验证与质量校验

**目标**：确保前三阶段改动不破坏正确性不变量。

**任务**（对应清单 T7）：按 `AGENTS.md` 质量校验流程执行。

**验收标准**：

- `cargo fmt` 通过；
- `cargo clippy --all-targets --all-features` 无新增告警；
- 文件指纹在无 hash 时正确回退 size+mtime（`cce-ingest-transfer/src/lib.rs` 现有测试通过）；
- 渲染指纹在配置/内容漂移与 schema 版本变化时触发重导出；
- 全扫兜底能检出 mtime 粒度内的同 size 二次修改（参考 `cce-scanner/src/walker.rs` 增量复用测试）；
- `volatile-runtime-state-*` 方案相关测试不回归。

**风险**：低。若 clippy 暴露存量告警，只处理本次改动引入的部分，不扩大范围。

## 7. 阶段顺序与依赖

```
阶段一（T1–T4，零行为变更，可立即开始）
   │
   ├─> 阶段二（T5，渲染指纹 schema）—— 可与阶段三并行，宜先做
   │        │
   └─> 阶段三（T6，常量收敛，可延后）
            │
            └─> 阶段四（T7，验证）—— 依赖阶段二、三完成
```

- 阶段一是纯文档/注释，零风险，作为第一步。
- 阶段二涉及已持久化指纹失配，宜在发布窗口前实施并提示重建成本。
- 阶段三因跨 crate 耦合风险，可独立评估后决定代码收敛或文档收敛，不阻塞阶段二。
- 阶段四汇总验证，依赖阶段二、三的改动落地。

## 8. 不变量守护清单

每个阶段完成后逐项确认：

1. watch 事件仍只是唤醒信号，变更判定仍由 fingerprint/hash 比对承担；
2. hash 复用仍是纯读优化，未被当作"未变化"结论；
3. 批处理部分失败仍不推进 baseline / epoch；
4. 渲染指纹任何输入漂移仍触发保守重导出；
5. 新增指纹语义（若有）已登记入术语表。

## 9. 开放问题

- **schema 版本标记的取值策略**：是单一全局常量还是按渲染输入类型分版本？建议第一阶段先用单一常量，若未来导出类型分化再拆。
- **术语表的落点**：独立放 `docs/architecture` 还是并入分析文档？建议并入分析文档作为单一事实源，`docs/architecture` 只做链接，避免两处维护。
- **阶段三代码收敛的收益边界**：若评估显示共享配置需要跨 crate 反向依赖，则以文档收敛为最终形态，不以"代码统一"为硬性目标。
