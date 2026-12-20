# File Watch 与 Fingerprint 作用及设计合理性分析

## 0. 结论摘要

| 主题 | 结论 |
| --- | --- |
| File watch 的作用 | 回答"何时去查"——只负责感知变化、唤醒增量流水线，本身不判定文件是否真的变了。项目存在**两套彼此独立**的 watch 入口，分别服务本地与远程部署。 |
| Fingerprint 的作用 | 回答"是否真的变了"——同一个术语在四个层次承载不同语义，是变更判定、幂等、恢复跳过与增量范围控制的事实基准。 |
| 两者关系 | watch 触发 → scanner 复用旧 hash（纯读优化）→ fingerprint 比对判定真变化 → ChangeDetector 以 SQLite hash 为唯一事实源 → 实体级增量 → 各 UpdateProcessor → 全扫兜底封住 mtime 粒度漏检窗口。 |
| 设计合理性 | 机制本身合理：判定与唤醒解耦、正确性兜底充分、增量成本有明确边界，契合"无向后兼容、优先长期可维护"规范。短板集中在**术语一致性、常量单一来源、文档时效性**这类可维护性问题，而非机制缺陷。 |

配套任务清单见 `docs/analysis/file-watch-fingerprint-tasklist.md`，分阶段修改方案见 `docs/plan/file-watch-fingerprint-clarity-plan.md`。

---

## 1. 取证范围与依据

- 分析对象：`kkkqkx123/code-context-engine`，以 `depth=1` 浅克隆并递归初始化全部子模块后取证。
- 执行前提：先行阅读仓库根 `AGENTS.md`，遵循其规范——正文用简体中文、代码标识/字段名保留英文、不贴大段完整代码（仅引用 `path:line`）、无向后兼容负担、优先长期可维护、避免 `unwrap` 与 `dyn`、不安全用法需登记于 `docs/archive`。
- 与既有规划文档的关系：`docs/plan/volatile-runtime-state-design.md` 与其 implementation 文档已覆盖"文件 watcher 的变更分类、抖动抑制、降级自愈"以及"运行态声明三端可见性"。本文**不重复**这些结论，只在 §2、§5 引用其既定决策作为边界条件；本文独有的增量视角是：把散落在多处的 fingerprint 语义做统一盘点，并评估 watch 与 fingerprint 之间的职责边界是否清晰。

---

## 2. File Watch：回答"何时去查"

### 2.1 两套入口并存

| 维度 | 本地事件驱动 watcher | Gateway 轮询 watcher |
| --- | --- | --- |
| 入口 | `crates/app/cce-orchestrator/src/hot_update/watcher/coordinator.rs:100` | `crates/app/cce-gateway/src/watch.rs:71` |
| 驱动 | `notify` 系统事件（inotify/FSEvents/ReadDirectoryChangesW），递归监听 | 定时轮询，默认 5s，大目录自适应 10/30s |
| 触发条件 | OS 文件事件 → `WatchEvent`（Created/Changed/Deleted/Renamed/ConfigChanged） | 每轮扫描后 fingerprint 比对出差异 |
| 输出 | 经 `hot_update_tx` 送入热更新协调器 | 生成 `IngestEvent` 推送远端 server |
| 场景 | server 与源码同机，实时热更新 | 源码在哪 gateway 跑哪，单向推送到远端（远端不回拉） |
| 启动约束 | 规范化路径必须落在 `project_root` 内；gateway 供给模式禁止启动（`services/watch.rs:125`） | 由 CLI 分支或常驻守护进程启动，共享 `SyncParams` 默认值 |

两套机制共存是**有意为之的部署形态差异**，不是重复实现：本地路径追求低延迟，远程路径无法依赖文件系统事件跨主机传播，只能轮询。二者共用 `cce-ingest-transfer` 的 fingerprint 比较语义（`cce-gateway/src/watch.rs:16`），避免判定口径漂移。

### 2.2 本地 watcher 的关键行为

- **事件转换**：`coordinator.rs:257` 把 notify 事件归类；重命名被显式拆解为 `Both → Renamed`、`From → Deleted`、`To → Created`（`coordinator.rs:277`），避免把重命名压成"旧路径 modified"导致新路径丢失。
- **同步到异步桥接**：`coordinator.rs:147` 用独立线程把同步 mpsc 的 notify 事件转入 async channel，减少一层转发任务。
- **背压与兜底**：`hot_update_tx` 为有界 channel，满时置位 `watch_event_overflow`（`coordinator.rs:30-37`），由事件循环转入全量重扫。
- **抖动与降级**：全局 debounce 合批；事件风暴持续超阈值时降级为 `PeriodicScan`，恢复后回到文件监听（`mode_switch.rs:120`）。降级态对外可见性已在 `volatile-runtime-state` 方案中决策（API `watch.rs:14` 的 `WatchMode`、`services/watch.rs:56` 从协调器取真实值），本文不再展开。

### 2.3 Gateway 轮询 watcher 的关键行为

- **增量扫描**：每轮用上一轮 entries 复用未变文件的 hash（`watch.rs:110`、`scan.rs:155`），复用是纯读优化，不参与变更判定。
- **变更判定**：三元组 `size + mtime + content_hash` 比对（`watch.rs:146-170`），有 hash 只比 hash。
- **全扫兜底**：`should_force_full`（`watch.rs:33`）在"满 60 轮"或"距上次全扫 300s"任一条件成立时强制重扫，封住 mtime 秒级粒度造成的漏检窗口。
- **回退阈值**：单轮变更数超过 `full_sync_threshold`（默认 100）时放弃事件路径，改用一次全量 sync（`watch.rs:187`）。
- **正确性细节**：batch 部分失败（`success=false` 或 errors 非空）时不推进 baseline（`watch.rs:46`），否则全扫会重算 hash 但不再重发事件，导致漏推静默丢失；推送前二次校验读取字节的 hash，漂移则丢弃等下一轮重收敛（`watch.rs:249`）。

---

## 3. Fingerprint：回答"是否真的变了"

### 3.1 四层语义总览

| 层次 | 载体 | 构成 | 用途 | 稳定性要求 |
| --- | --- | --- | --- | --- |
| ① 文件指纹 | `BaselineFingerprint`（`scan.rs:83`） | size + mtime + content_hash | 变更检测的事实基准 | 有 hash 比 hash，无 hash 回退 size+mtime |
| ② 内容 hash | `chunk_hash` / manifest（`cce-ingest-transfer/src/lib.rs:9`） | 全内容 SHA-256 | 幂等键、manifest 版本、chunk 校验 | 跨进程稳定，不能依赖 Rust 默认 hasher |
| ③ 渲染指纹 | `render_fingerprint`（`cce-export/src/fingerprint.rs:43`） | export 配置 + NL 配置 + grouper + 关系 epoch + 摘要 + 内容 hash | 恢复时决定跳过还是重新导出 | 任何输入漂移都必须触发重导出 |
| ④ 符号指纹 scope | `stable_symbol_fingerprint`（`relation_support.rs:21`） | 依赖闭包内符号的稳定指纹 | 控制关系图增量重建范围 | 超出比例阈值即放弃增量、全量重建 |

"fingerprint"在代码中同时指这四件事，是理解本项目最大的术语障碍：它们共享"对某个对象做确定性摘要"的思想，但判定对象与失效语义完全不同。

**判据**：遇到一段 fingerprint 相关代码时，按以下顺序判断它属于哪一层——

1. 若判定对象是"某个路径在当前扫描轮次是否变化"、输入含 size/mtime/hash 三元组 → ① 文件指纹；
2. 若判定对象是"这段字节的身份"、用于幂等键/manifest 版本/chunk 校验 → ② 内容 hash；
3. 若判定对象是"这份导出文档是否可按原样恢复"、输入聚合了配置与 epoch → ③ 渲染指纹；
4. 若判定对象是"关系图增量重建该覆盖多大范围"、输入是依赖闭包内符号 → ④ 符号指纹 scope。

术语表是本主题单一事实源，后续新增指纹语义须在此登记；`docs/architecture` 只做链接，不复制表格。

### 3.2 文件指纹与内容 hash（①②）

- `fingerprints_match`（`cce-ingest-transfer/src/lib.rs:66`）体现核心策略：**任一侧有 hash 就只比 hash，否则回退 size+mtime**。hash 是权威，size/mtime 只是无 hash 时的降级比较与幂等键。
- `manifest_version_for_entries`（`cce-ingest-transfer/src/lib.rs:42`）用 FNV-1a 对排序后的 (identity, size, content_hash) 做稳定哈希，使中断的推送可续传而不重传已收 chunk。
- 复用与判定分离：scanner 的 `scan_incremental_report`（`cce-scanner/src/walker.rs:393`）用 (size, mtime) 复用旧 hash 以省去重读，但**复用决策永不参与变更判定**（`scan.rs:142` 注释明确）。这一分离是正确性的关键：若把复用当作"未变化"，mtime 粒度内的二次修改会被永久隐藏。

### 3.3 渲染指纹（③）

- `render_fingerprint`（`fingerprint.rs:43`）把导出文档"钉"在生成它的全部输入上：export 配置、`ast_to_nl` 配置、grouper 指纹、关系 epoch、摘要内容、源码 hash，各项用 `0xff` 分隔后做 SHA-256。
- `should_skip_export`（`export_fingerprint.rs:70`）在恢复时重算指纹，仅当与持久化值相等才跳过导出；缺失指纹（旧检查点）或任一配置/内容漂移一律保守重导出。这是"无向后兼容负担"规范的正确落地——用重做代替兼容判断。

### 3.4 符号指纹 scope（④）

- `symbol_fingerprint_scope`（`relation_support.rs:21`）取替换文件集合在 old/new 两张图中的传递依赖方与被依赖方闭包，对该闭包内符号做稳定指纹；只比较闭包可把 delta 成本限定在变更规模（`delta.rs:43`）。
- 成本闸门：`scope_exceeds_ratio`（`relation_support.rs:14`）与配置 `max_fingerprint_scope_ratio`（默认 0.5，`cce-config/src/modules/relation.rs:242`）在闭包超过项目文件数一定比例时放弃增量、回退全量重建——坦率承认"增量退化为 O(project)"时不值得继续。
- `collect_candidate_dependents`（`relation_support.rs:96`）用带权 BFS（import 边权 1、caller 边权 2）收集需重建的依赖方，深度超限时置 `truncated` 让调用方回退全量，而不是发布一张含陈旧深层级边的图。

---

## 4. 协作链路与不变量

```
watch 唤醒（A 或 B）
  → scanner 用 (size,mtime) 复用旧 hash（纯读优化）
  → fingerprint 比对判定真变化
  → ChangeDetector（SQLite hash 为唯一事实源，change_detector.rs:5）
  → FileProcessor 实体级变更检测
  → UpdateProcessor 系列（BM25 / Embedding / Summary / Relation / deletion / rechunk）
  → 强制全扫封住 mtime 粒度漏检窗口
```

支撑这条链路的三条不变量，改动时必须守住：

1. **判定与唤醒解耦**：watch 事件只是"可能有变化"的信号，真正的变更判定永远落到 hash 比对，避免 OS 事件重复/乱序造成误判。
2. **复用不参与判定**：hash 复用只省 IO，绝不作为"未变化"的结论；靠周期性全扫兜底 mtime 粒度。
3. **失败不推进基线**：任何批处理部分失败都保留旧 baseline 或旧 epoch，让未应用变更在下一轮被重新检测，杜绝静默丢失。

---

## 5. 设计合理性评价

### 5.1 合理的部分（占主流）

1. **职责分离干净**：watch 负责"唤醒"，fingerprint 负责"判定"，ChangeDetector 以 SQLite 为唯一事实源（`change_detector.rs:5`），内存复用仅作读优化——避免缓存与事实漂移。
2. **抗 mtime 粒度漏检**：本地 10 次扫描、gateway 60 轮/300s 强制全扫（`watch.rs:33`、`change_detector.rs:24`），专门封住"同 size 同 mtime 的二次修改"窗口。
3. **正确性优先的细节**：rename 拆解、batch 部分失败不推进 baseline、推送前二次 hash 校验、溢出转全量重扫——都体现了"宁可重做、不可静默丢失"的取向。
4. **确定性指纹**：渲染指纹用 SHA-256 而非 Rust 默认 hasher（`fingerprint.rs:40`），保证跨进程重启可比；内容 hash 与 manifest 版本共用共享内核，避免 gateway/server 两端漂移。
5. **增量成本有边界**：scope ratio（0.5）与 `affected_files` 限定（`delta.rs:43`）坦率处理"增量退化全量"，而不是让成本失控。
6. **契合项目规范**：缺失指纹一律保守重做，符合"无向后兼容"；枚举与确定类型分发契合"最小化 dyn"。

### 5.2 值得商榷的部分（任务来源）

| 编号 | 问题 | 影响 | 严重度 |
| --- | --- | --- | --- |
| C1 | `fingerprint` 一词承载四层语义，无统一术语表 | 新维护者易误读"这个 fingerprint 指哪个"；跨模块沟通成本高 | 中 |
| C2 | 渲染指纹用 `0xff` 拼接字段（`fingerprint.rs:60`），字段增删/重排时靠顺序隐式约束，无显式 schema 版本 | 配置结构演进时可能与旧指纹意外碰撞或语义漂移；缺可追溯的版本锚点 | 中 |
| C3 | "全扫节奏"常量分散：本地 `FULL_SCAN_INTERVAL=10`（`change_detector.rs:24`）、gateway `60 polls/300s`（`watch.rs:21`）、`ModeSwitchConfig`（`mode_switch.rs:31`）各自定义 | 调参需多处同步，易遗漏；无单一来源难以整体调优 | 中 |
| C4 | `docs/storage/cache-refactor.md` 描述的是"三层缓存冗余"旧方案，与当前"SQLite 为唯一事实源"实现已不同，且未标注归档 | 误导读者以为现状仍是旧架构 | 低 |
| C5 | gateway 与本地 watcher 的 hash 比对/全扫 cadence 各写一套（虽底层 `fingerprints_match` 共享） | 行为参数不一致（10 vs 60/300s）属场景差异可接受，但缺少说明文档解释为何不同 | 低 |

### 5.3 总体判断

机制设计是**合理**的：检测与判定解耦、正确性兜底充分、增量成本有明确边界，且契合项目"无向后兼容、优先长期可维护"的规范。需要改进的不是机制骨架，而是**术语一致性（C1）、指纹 schema 可追溯性（C2）、常量单一来源（C3）与文档时效性（C4/C5）**这类可维护性问题。这些问题不阻塞正确性，但会随项目演进而放大维护成本，宜按 `docs/plan/file-watch-fingerprint-clarity-plan.md` 分阶段收敛。

---

## 6. 取证锚点速查

| 主题 | 关键位置 |
| --- | --- |
| watcher 本地启动与事件桥接 | `crates/app/cce-orchestrator/src/hot_update/watcher/coordinator.rs:100,147,257` |
| rename 拆解 | `coordinator.rs:277` |
| 事件风暴降级 | `crates/app/cce-orchestrator/src/hot_update/mode_switch.rs:120` |
| gateway 轮询主循环 | `crates/app/cce-gateway/src/watch.rs:71` |
| gateway 全扫兜底 | `watch.rs:21-36` |
| gateway baseline 推进约束 | `watch.rs:38-48,218-226` |
| 文件指纹结构 | `crates/app/cce-gateway/src/scan.rs:83-116` |
| 内容 hash / manifest | `crates/infra/cce-ingest-transfer/src/lib.rs:9,42,66` |
| scanner 增量复用 | `crates/infra/cce-scanner/src/walker.rs:393` |
| SQLite 唯一事实源 | `crates/app/cce-orchestrator/src/hot_update/change_detector.rs:5,181` |
| 渲染指纹 | `crates/app/cce-export/src/fingerprint.rs:43`；`crates/app/cce-orchestrator/src/export/export_fingerprint.rs:70` |
| 符号指纹 scope | `crates/app/cce-orchestrator/src/hot_update/processors/relation_support.rs:14,21,96` |
| scope ratio 配置 | `crates/core/cce-config/src/modules/relation.rs:178-186,242` |
| delta 范围限定 | `crates/parser/cce-codegraph/src/index/delta.rs:43` |
