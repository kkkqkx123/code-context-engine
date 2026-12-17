# 符号解析与关系图构建流水线：问题分析与修改方案

## 分析范围

本次分析覆盖从 `build_and_publish_relations`（orchestrator 关系收尾阶段）出发，到 cce-codegraph 符号表注册、跨文件类型传播、关系解析、快照发布的完整链路。核心文件：

- `crates/app/cce-orchestrator/src/index/orchestrator/finalize/relations.rs`
- `crates/app/cce-orchestrator/src/index/relation_build_spool.rs`
- `crates/parser/cce-codegraph/src/index/builder.rs` 及 `file_processor.rs`
- `crates/parser/cce-codegraph/src/index/resolver.rs`
- `crates/parser/cce-codegraph/src/symbol_table/project.rs` 及子模块
- `crates/parser/cce-codegraph/src/index/build_store.rs`、`build_symbol_view.rs`

## 流水线概述

1. **初始化**：从 spool 取项目符号表与解析配置，构造 `BuildSymbolView`（SQLite 磁盘存储 + 内存缓存），复用缓存的构建配置解析器生成合成配置文件节点并追加进 spool。
2. **符号注册**：spool 第一遍回放。`prepare`（纯函数）在工作线程并行，`apply`（写入本地符号表、安装包、插入传播候选）在主线程按插入顺序回放，保证与串行结果位级一致。
3. **跨文件类型传播**：多轮定点迭代，每轮仅解码候选文件，安装推理上下文并写回传播出的返回绑定；一轮无变化即收敛。最多 `max_propagation_depth` 轮。
4. **实体注册与关系解析**：spool 第二、三遍回放。实体注册沿用两段式并行；关系解析在无插件时并行 visit，边写入经 build store 锁串行化。解析顺序：作用域链 → 提升名/接收者类型推断 → 参数类型提取 → 候选名逐层尝试（带命中/未命中备忘录），本地绑定优先，未命中走外部分类与标准库过滤。
5. **收尾与发布**：四路文件计数对账、隐含层次边推导、治理边注入、生成 canonical 快照并发布，spool 转为热更新解析缓存，状态机标记 Relation 阶段成功。

架构整体健康：确定性回放、位级一致注释、计数对账、候选截断告警等不变量均有代码兜底。以下为发现的问题与对应修改方案。

---

## 正确性问题

### C1：热更新负缓存失效不完整（严重度：高）

**问题**：`resolution_cache` / `negative_cache` 的键为 `(caller_file, name, bool)`，不包含符号表版本。`invalidate_cache_for_file`（热更新路径）只按 `caller_file == 目标文件` 失效正向条目并按文件失效负缓存，但负缓存条目的键文件是"调用方文件"——其他文件对新增符号曾解析失败的 miss 缓存不会失效。热更新新增符号后，调用方文件对同一名字的解析会继续命中旧 miss，表现为源码可解析、关系图缺边。

**修改方案**：在 `invalidate_cache_for_file` 中，先提取该文件插入的全部符号简单名，然后按"被缓存的名字 == 简单名，或以 `::简单名` 结尾，或等于限定名"的条件清理负缓存与正缓存（与 `invalidate_cache_for_symbol` 的失效条件对齐）。更稳妥的做法是在符号表侧维护一个简单名到调用方缓存键的倒排小索引，使失效从全量扫描降为定向清理；规模可控时可直接复用现有的全条目扫描逻辑。

### C2：锁中毒时文件被静默跳过（严重度：中）

**问题**：关系解析 pass 中收集 `relation_paths` 使用 `if let Ok(mut paths) = relation_paths.lock()`，锁中毒时该文件静默不入列，后续 `mark_phase_complete` / `mark_success` 会漏标该文件，导致状态机与实际已解析的图不一致。

**修改方案**：改为无条件恢复式访问（对 poisoned lock 直接取回内部数据），路径收集在任何情况下都不丢文件。同类写法在该函数内只有一处，一行修改即可。

### C3：传播定点截断无告警（严重度：低）

**问题**：传播写回最多 `max_propagation_depth` 轮，超限时链式推断静默停留在半解析态。候选截断有 error 级上报与对账失败降级，而传播不收敛没有任何可观测信号，观测性不对称。

**修改方案**：轮次用尽且最后一轮仍有变更时，记录 warn 级日志（含轮数、候选数、剩余变更文件数），并在阶段指标中新增 `propagation_not_converged` 计数，使大项目可据此调大深度配置。

### C4：解析 pass 的 visit 内部失败不可见（严重度：低）

**问题**：`for_each_parallel` 的 visit 闭包返回 `()`，`resolved_files` 统计的是 visit 被调用次数；单文件解析中途出错仍会计数，部分失败被掩盖，最终只能依赖 stored_modules 对账兜底，且对账通过也无法证明每条边都解析成功。

**修改方案**：在 `visit_one` 中包一层错误捕获路径：解析函数已有错误日志的基础上，为 visit 增加每文件失败计数（原子累加），收尾时若大于零则与既有对账一并写入 errors，使部分失败可被运营方感知。

### C5：简单名候选顺序属脆弱不变量（严重度：低，备忘）

**问题**：`simple_name_candidates` 来自 DashMap bucket 内 push 顺序。冷构建因注册串行回放而安全；仲裁失败时弃权（返回 None）的设计也保证了不误绑。但热更新 delta 插入时 `Vec<SimpleNameEntry>` 的顺序稳定性缺少显式保障，属于脆弱不变量。

**修改方案**：在候选组装出口处对同名多条目按确定键（文件路径 + 实体 ID）排序兜底，成本为每文件一次小排序，换取跨版本确定性；同时补一条回归测试固定该行为。

---

## 性能问题

### P1：解析 pass 的单 SQLite 连接与全局锁（严重度：高）

**问题**：`BuildRelationStore` 的连接为单一 Mutex 包裹，并行解析的所有边写入最终串行化在一把锁上；并行收益只覆盖解析计算部分，边写入密集的项目会退化为准串行。

**修改方案**：优先验证而非直接重构——先观察阶段指标中 `relation_resolve_match_ms` 与 CPU 占用是否背离。确认瓶颈后可按路径哈希把边写入分片到多个 SQLite 连接（分片写、读侧合并），或维持单连接但将边数据先在工作线程组装为紧凑二进制块、主线程批量落库，减少锁持有次数。

### P2：全局 resolution_cache 为单 Mutex LRU（严重度：中）

**问题**：并行解析时每条关系都要读写这把锁，是明显争用点；`negative_cache` 等已用 DashMap，唯独正向缓存保守。

**修改方案**：将正向 LRU 改为分片结构（按 caller_file 哈希分 N 片，每片独立锁与 LRU），或改为线程本地缓存 + 收尾合并。注意与 C1 的失效逻辑联动：失效操作需遍历所有分片。

### P3：传播轮重复解码候选文件（严重度：中）

**问题**：传播每轮对全部候选文件完整解码、反序列化、重装推理上下文，深度为 D 时候选文件被解码 D 次。

**修改方案**：单轮内如果候选数超过阈值，可将解码结果与安装的推理上下文在轮间保留（候选文件集合静态已知，内存增量可按候选数上界预估并设置驻留上限）；至少可在候选解码层加一层按 index 的结果缓存，使轮间仅重装上下文而不再反序列化。

### P4：诊断逻辑驻留热路径（严重度：低）

**问题**：`process_relations` 中每条 raw relation 仍要遍历同 caller 的全部 local calls 做 span 重叠诊断，tracing 未开启时也照样计算。

**修改方案**：用 `tracing::enabled!` 门控该诊断循环，或仅当检测到重叠时再构建详细字段。

### P5：路径收集的重复克隆与逐文件加锁（严重度：低）

**问题**：`visit_one` 中每文件一次 Mutex 加锁 + 两次 `PathBuf` 克隆。

**修改方案**：随 C2 一并处理：用恢复式锁消除 `if let Ok` 分支；克隆链可精简为单次。属顺手优化，不单独开变更。

---

## 实施顺序建议

1. 先做 C2、P4、P5（一行级修复，风险极低）。
2. 再做 C1（含回归测试：热更新新增符号后，验证其他文件对同名符号的 miss 缓存被失效）。
3. 视指标决定 P1、P3 的重构深度；P2、C3、C5 可并入相应变更一并落地。

## 验证方式

- C1/C5：新增单元测试覆盖热更新失效与候选确定性；
- C3/C4：新增断言阶段指标与错误列表的用例；
- P1/P2/P3：用现有关系构建阶段计时指标（`relation_register_ms`、`relation_resolve_match_ms` 等）在大型 fixtures 上做前后对比。
