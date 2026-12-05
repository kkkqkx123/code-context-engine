# 关系索引 large 档性能与内存占用分析

## 背景与结论

本文先在 devs 上用 `5ccad76f` 复现问题：medium 档完成且无回退；large 档（50,000 文件）在跨文件传播阶段跑到 40,000 文件后主动中止。随后按本文分析完成改进并再次复测，large 档已完整跑完。最终结论如下：

- 改进前的 large 不是死锁。进程持续占用约 90% CPU，系统调用计数持续增长，日志按每 10,000 文件推进；只是工作量随文件数呈近似二次放大，50,000 文件档实际不可接受。
- 主要耗时来自两处重复的全量重建：跨文件传播阶段的 `CrossFilePropagator::insert_file()` 先移除该文件再重建按名字聚合的索引；符号注册收尾的 `write_name_candidate()` 每次插入都扫描同一名字桶的现有条目。
- 复测中又定位到 artifact 阶段的两个额外瓶颈：按文件导出查询缺少 `(path, seq)` 索引，以及每个实体都做一次 `symbol_keys` 随机查询。
- 改进后 large 完整跑完：50,000 文件、674,984 实体、724,984 关系节点，墙钟约 37.9 分钟，峰值 RSS 2,343,540 KiB（约 2.23 GiB）。medium 墙钟从改进前 154,535.8 ms 降到 87,304.3 ms。
- 磁盘化工作集继续控制 qualified 符号、模块记录和候选桶的常驻内存；两档候选裁剪均为 0，持久符号条目随语料增长（134,987 → 1,349,987），关系节点与文件数比例保持一致。

## 改进前的 large 实测现象

- 批次阶段结束后进入关系构建时 RSS 已为 1,373,064 KiB。
- 符号注册 50,000 文件完成时 RSS 为 1,924,412 KiB；从关系构建开始到该阶段结束约 76 分钟。
- 跨文件传播每 10,000 文件约需 15–20 分钟；到 40,000 文件时总耗时约 2 小时 29 分钟，因此主动中止，未写出 large TSV 行。
- 中止时 `VmRSS` 为 1,876,824 KiB，`VmHWM` 为 2,181,436 KiB（约 2.08 GiB）；传播阶段内存基本平稳。
- 与历史 large 档约 10 GB 峰值相比，内存收敛有效；但 wall 时间从历史数分钟级恶化到数小时级，不能用“内存换时间”解释，属于算法与 SQLite 访问模式问题。

## large 卡住的原因

### 1. 传播阶段重复插入触发按名字索引的全量重建

完整关系构建包含两次 spool 重放：

1. 符号注册重放：`SymbolTableBuilder::add_file()` 为每个文件写入类型上下文，并调用 `insert_cross_file_for_file()`，把返回类型、参数类型、字段类型写入 `CrossFilePropagator`，随后通过 `forget_type_inference_context()` 只丢掉每文件的类型上下文，传播器中的全局缓存和按文件索引保留。
2. 传播重放：`install_type_context()` 重新构造当前文件类型上下文，然后再次调用 `insert_cross_file_for_file()`。

问题在于 `CrossFilePropagator::insert_file()` 开头无条件调用 `remove_file()`。`remove_file()` 一旦删掉了该文件的记录，就会认为 `name_index`、`param_name_index`、`field_name_index` 这三个按名字聚合的索引已经失效，于是遍历 `file_return_index`、`file_param_index`、`file_field_index` 中其余所有文件条目进行重建。

因此传播第 k 个文件时，会重扫前面约 k 个文件已经写入的传播器条目：

- medium：5,000 文件，约 2,500 万次条目遍历，表现为约 40 秒传播耗时。
- large：50,000 文件，约 25 亿次条目遍历，且每次遍历还伴随 DashMap 查找和字符串键克隆，耗时被放大到小时级。

这不是解析算法本身变慢，而是同一套解析逻辑被重复的全量索引维护包裹了 O(N²) 的工作量。

### 2. 每次插入文件都清空 overload 结果缓存

`insert_file()` 同时清空 `overload_cache`。传播重放中每个文件都会插入一次，因此前面积累的 `(name, language, arg_shapes)` 解析结果对后续文件全部失效。文件之间共享同名调用形状时，只能反复重新遍历候选、计算形状特异性并排序。

该缓存本身容量固定（16,384 条），内存没有失控，但频繁清空把本应摊薄的候选排序成本重新变成重复工作。

### 3. 名称候选落库采用逐桶扫描的上限维护

`BuildSymbolView::install_candidate()` 最终调用 `BuildRelationStore::write_name_candidate()`。每次插入都执行：

- 对 `(name, arity_key)` 桶执行 `COUNT(*)`；
- 查询同 JSON 是否已存在；
- 达到上限时再按 `sort_key` 找出最差候选并删除；
- 最后插入新候选。

`(name, arity_key)` 有索引，但 `COUNT(*)` 仍需扫描桶内全部行。合成夹具大量复用 `fn_00000` 一类名字，桶很快增长到默认上限 65,536；符号注册阶段需要写入约 67 万符号，越往后每次插入成本越高。这解释了 large 符号注册阶段约 76 分钟，而 medium 同阶段仅约 36 秒。

把上限从较小值调到 65,536 可以消除裁剪失败，但代价正是单次桶扫描变长；单纯继续提高上限会把运行时问题继续放大。

### 4. 候选读取按整个兼容桶返回并排序

`BuildSymbolView::candidates()` 会把所有兼容 arity 的候选桶整体加载到临时 `Vec`，再按 `sort_key` 排序返回。桶上限为 65,536 时，单次调用可能构造并排序一个很大的临时向量。工作集 LRU 只限制“缓存了多少桶”，不限制“一次返回多少候选”和“一次排序多少候选”。

medium 尚未触发该路径的高成本；large 一旦进入关系解析阶段，重复同名调用会成为新的时间瓶颈。

### 5. 导出 spool 的路径查找是线性扫描

`ExportSpool` 的 `entries` 是 `Vec<(String, PathBuf)>`，`load_chunks()` 和 `load_summary()` 按路径线性查找对应 payload。50,000 文件时导出回放会再产生一次 O(N²) 的路径比较。当前 large 尚未跑到导出阶段，但这是已经存在的同类隐患。

## 当前内存控制机制

现有实现已经建立以下控制点：

- 扫描清单写入操作本地 SQLite，`FileIndexer` 按批查询，不再持有全量 `Vec<FileEntry>`。
- 关系输入和导出输入分别写入磁盘 spool，每轮只回放一个解析文件；artifact 按行流式写出，导出摘要也写入磁盘 spool。
- `BuildRelationStore` 承载模块记录、局部符号、全局/命名空间 qualified 键、名称候选与类型索引；`BuildSymbolView` 只保留有界工作集：
  - 模块记录 LRU：默认 128 条、96 MiB 预算；
  - 名称候选桶 LRU：默认 4,096 桶、64 MiB 预算；
  - 全局与命名空间 qualified LRU：各 4,096 条；
  - 单桶候选上限默认 65,536，超限计数并使 manifest 失败，不静默丢候选。
- `ProjectSymbolTable::clear()` 与 `clear_cache()` 统一清理 qualified LRU 和解析缓存；`rebuild_namespace_symbols()` 从持久表重建命名空间投影，不把全量 key 回灌内存。
- 全量构建开始时释放 orchestrator 的上一代内存快照和 exporter 增强引用；查询走 runtime 的磁盘分片快照。
- `capacity_counts()` 把常驻估算与持久化总量拆开；medium 上 `symbol_table_entries` 为 8,194，`symbol_table_persisted_entries` 为 134,987。
- `BuildSymbolView` 的模块和候选缓存同时受条目数与字节预算约束；`resolution_cache` 为 4,096 条 LRU，负缓存也有上限。
- 跨文件传播器的 `overload_cache` 固定 16,384 条；`name_to_ids` 按 `(name, arity)` 分桶并受上限约束。

这些机制解释了 medium/large 峰值 RSS 没有回到数 GiB，也解释了常驻符号条目在不同语料上保持恒定。

## 仍可能导致无界增长的部分

| 位置 | 增长维度 | 风险 |
| --- | --- | --- |
| `CrossFilePropagator` 的 `return_type_cache`、`param_type_cache`、`field_type_cache`、`name_index`、`name_to_ids`、`name_arities`、`param_name_index`、`field_name_index` | 实体数、名字数 | 只有单桶上限和 overload 缓存上限，没有总条目上限；大型项目会线性增长。 |
| `CrossFilePropagator` 的 `file_return_index`、`file_param_index`、`file_field_index` | 文件数 × 每文件符号数 | 传播阶段一直保留到 `drop_invalidation_indexes()`，期间峰值随已处理文件数增长；这也是全量重建的源数据。 |
| `ProjectSymbolTable.simple_name_index` | 每个名字下的 `Vec<SimpleNameEntry>` | 只按名字键计数，桶内向量随重复名字和文件数增长；`capacity_counts()` 未计入桶内条目。 |
| `SymbolTableBuilder.flat_symbols` | 导出符号总数 | 符号注册重放期间持续 push，直到 `finish()` 才批量落库；50 万级符号会形成很大的临时向量。 |
| `ProjectSymbolTable.entity_id_cache`、`file_symbol_contrib`、`file_type_contrib`、`wildcard_expansion_cache`、`inference_cache`、`call_frequency`、`overload_sets`、`overload_by_name`、`global_type_index` | 符号数、文件数、类型数 | 均为DashMap/RwLock 容器，无统一容量回收；`clear_cache()` 只覆盖其中一部分。 |
| `RelationBuildSpool.entries`、`ExportSpool.entries` | 文件数 | 路径与 payload 路径常驻内存；payload 内容在磁盘，但索引向量随文件数线性增长。 |
| `FullIndexContext.errors` | 失败文件数 | 每个失败保留一条字符串，失败率高时线性增长。 |
| 已发布快照与运行时各项目的分片视图 | 项目数 × 单项目图规模 | 全量重建期间释放了旧快照，但多项目服务下每个项目仍可持有一份；项目数增长时总量无上限。 |

## 指标盲点

- `symbol_table_entries` 的主要分量来自 `simple_name_index.len()`，即“不同名字的键数”，不是桶内条目数。重复名字极多的合成项目里，真实驻留条目可以远大于该值。
- `symbol_table_estimated_bytes` 用“条目数 × 128 字节”粗估，未按候选 JSON、类型绑定、`TypeBinding` shape、路径字符串等实际大小计量。
- `BuildSymbolView` 的候选字节估算只覆盖缓存桶；SQLite 中的持久行、写事务临时页、spool 条目向量和传播器全局缓存不在该口径内。
- 本轮 large 在传播阶段 RSS 稳定在约 1.9 GiB，但无法仅凭现有 TSV 把这部分归因到具体容器；需要按结构采样才能确认主因。

## 建议处理顺序

1. 去掉传播重放中的重复 `insert_cross_file_for_file()`：传播阶段已经有 `install_type_context()` 构造的当前文件上下文，应直接传播当前文件变量，不再重新插入传播器条目。这是解除 large O(N²) 的首要改动。
2. 修改 `CrossFilePropagator::remove_file()` 的失效粒度：避免每次单文件移除都重扫所有文件重建按名字索引；批量构建应在全部插入完成后统一重建一次，或用版本号避免全量扫描。
3. 停止在 `insert_file()` 中逐文件清空 `overload_cache`，改为按文件贡献做精确失效，或在批量传播结束后统一清理。
4. 为 `write_name_candidate()` 维护桶计数的持久元数据，去掉每次插入的 `COUNT(*)` 全桶扫描；上限触发时只做一次有序淘汰，避免逐条 JSON 解码比较。
5. 把 `flat_symbols` 改为按文件流式写入 `BuildRelationStore`，取消全量临时向量。
6. 把两个 spool 的 `entries` 向量替换为按路径索引的磁盘表或 HashMap，消除导出回放的线性路径查找。
7. 为无界缓存增加总条目预算并纳入 `capacity_counts()`；至少覆盖 `entity_id_cache`、`simple_name_index` 桶内条目、传播器全局缓存、`overload_sets` 与 `global_type_index`。
8. 增加按结构的 RSS 与条目数采样，并在 large 冒烟中设置明确超时和阶段进度输出，避免再次出现只能靠长跑观察的情况。

## 已实施的改进

以下改动均已在 devs 上通过质量门禁（check、clippy 无警告、fmt、cli/server 构建、lib 测试 258 通过），并完成 medium 与 large 复测：

- 去掉最终化阶段的重复跨文件插入。符号注册重放已经把返回类型、参数类型、字段类型写入跨文件传播器，最终化阶段不再重新插入，只保留基于已安装上下文的当前文件变量传播。
- 新文件插入不再触发全量索引重建。`insert_file` 仅在该文件已有传播器贡献时才执行移除重建；全新文件的插入直接追加，不再重扫其余所有文件的条目。
- 名称候选桶计数改为内存维护。构造时一次性按 `(name, arity_key)` 预聚合现有行数，后续插入与上限淘汰只更新缓存计数，不再每次执行全桶 `COUNT(*)` 扫描。
- 导出按文件查询补上 `(path, seq)` 索引，`imports` 与 `exports` 的查询语句在 artifact 构造中一次准备、逐文件复用，不再每文件重新准备。
- 符号键查询改为批量预加载。artifact 构造开始时一次性读出全部 `symbol_keys` 行，实体遍历时直接按标识查内存映射；实体行查询顺带取出所属文件与实体内容，能派生键的直接派生，不再逐实体回查数据库。
- 符号注册收尾改为流式落库。磁盘构建视图存在时，每文件结束即把该文件的扁平符号排空并批量写入，不再累积到 `finish` 时一次性写入。
- 导出 spool 增加按路径哈希索引，`load_chunks` 与 `load_summary` 改为常数时间查找，导出回放不再做线性路径比较。

如实记录未改动的部分：`insert_file` 内的 `overload_cache.clear()` 仍是每次插入清空；候选读取仍按整个兼容桶加载并排序；传播器全局缓存与各无界容器仍无总容量上限。这些是后续优化的候选，不是本次复测的结论前提。

## 复测结果

- medium（5,000 文件）：墙钟由 154,535.8 ms 降至 87,304.3 ms；关系阶段由 117,769 ms 降至 49,498 ms，其中符号注册约 30,507 ms、跨文件传播由 38,863 ms 降至 421 ms、artifact 约 1,172 ms、发布落库约 4,543 ms。峰值 RSS 为 470,700 KiB，持久符号条目 134,987，两类候选裁剪均为 0，关系节点 72,484，与文件数比例保持一致。
- large（50,000 文件）：完整跑完，50,000/50,000 文件，674,984 实体，50,000 向量，724,984 关系节点，178 分片，500 批次。墙钟约 37.9 分钟，其中关系阶段约 1,908,553 ms（符号注册约 1,703,317 ms、传播约 4,023 ms、artifact 约 12,071 ms、发布落库约 54,679 ms）。峰值 RSS 为 2,343,540 KiB（约 2.23 GiB），持久符号条目 1,349,987，两类候选裁剪均为 0。
- relation query matrix（medium，优化后）：`caller_out` 冷查询 p50 约 94 ms、p95 约 98 ms，热查询均为 0 ms；`both_2` 冷查询 p50 约 83 ms、p95 约 84 ms，热查询均为 0 ms；两组错误数均为 0。
- 对比历史 large 档约 10 GB 峰值：本次峰值约 2.23 GiB，内存收敛保持；传播阶段已不再是瓶颈，符号注册成为剩余主要耗时（约占 large 墙钟的四分之三），下一步应优先处理注册阶段的逐条写入与重复 JSON 编解码。
- 符号注册优化后（按文件事务、语句缓存、去重查询消除，见 `docs/plan/relation-index-symbol-register-write-amplification.md`）：medium 墙钟进一步降至 70,200.2 ms（注册 17,414 ms，约 -43%）；large 墙钟降至约 33.7 分钟（注册 1,457,893 ms，约 -14.4%），峰值 RSS 约 2.26 GiB，全部一致性计数不变，query 矩阵无回退。注册仍是最大单项，但已从写入放大转向必要写入本身。后续方向见 `docs/plan/relation-index-symbol-register-remaining-design.md`。
- 按符号批量写入后（本轮）：medium 墙钟进一步降至 57,696.3 ms，其中注册 17,414 ms → 4,968 ms（约 -71%）；峰值 RSS 464,520 KiB；持久符号条目、关系节点、裁剪计数与之前完全一致；新增文件贡献值计量正常输出。query 矩阵：冷查询 p95 与之前同量级，热查询均为 0 ms，错误数 0。large 档走完关系构建全部里程碑（含 artifact 落成），注册阶段推进速度快于上一轮，但完整 TSV 行缺失：在发布后阶段出现单线程纯 CPU 空转、无块设备 IO，最终只能终止。该路径本轮未改动且 medium 同路径正常，判定为规模相关的既有问题，不是本轮回归，已记入剩余方案文档待单独排查。

## 数据出处

- 优化前 medium 与 query 结果：`.bench_logs/gapfix-5ccad76f-full_pipeline_stages.tsv`、`.bench_logs/gapfix-5ccad76f-relation_query_matrix.tsv`
- 优化前 large 中止状态：`.bench_logs/bench-gapfix-5ccad76f-large-partial.txt`
- 优化后 medium 与 large 结果：`.bench_logs/gapfix-opt4-5ccad76f-full_pipeline_perf.tsv`、`.bench_logs/gapfix-opt4-5ccad76f-full_pipeline_stages.tsv`
- 优化后 query 结果：devs `/data/kkkqkx/cce/bench-gapfix-opt4-5ccad76f-query-medium.log`
- 远端日志位于 devs 的 `/data/kkkqkx/cce/bench-gapfix-opt4-5ccad76f*.log` 与 `/data/kkkqkx/cce/verify-gapfix-opt4-5ccad76f.log`。
