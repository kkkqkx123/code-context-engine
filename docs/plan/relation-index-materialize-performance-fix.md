# 物化全图性能问题分析与修改方案（large probe 104 分钟）

## 1. 问题定级与阻塞范围

large（5 万文件 / 67.5 万实体 / 178 分片）不跳过 probe 时，索引＋发布约 12 分钟完成，
probe 的物化阶段单核 100% 空转 104 分钟、无任一分段完成、RSS 平坦 2.87GB，最终只能终止。
medium 同路径 77 秒完成（其中 pairs 占 75 秒）。

阻塞范围（诚实界定）：
- 被阻塞的只有“不跳过物化的 large 全量验证”这一项。
- 未被阻塞：medium 全链路、query 矩阵、skip 物化的 large 完整 TSV（12 分钟，计数全对）、
  全部 lib 门禁。生产查询走分片懒加载，从不全量物化，不受影响。

内存预算与死锁问题已排除（见第 2.4 节），不要往这个方向投入。

## 2. 根因分析

物化（`materialize_merged_index`）对 67.5 万实体做了**六次全量回读**，全部串行单线程：

1. `for_each_entity`：遍历 178 个分片，每分片经 `load_shard` 从 DB 读构件、反序列化、
   再经 `build_index` 逐实体单条重建（`add_function_with_path` 逐条走按名桶扫描，
   `register_symbol_key` 逐条注册，外加全实体 clone 进暂存 Vec）。
2. `for_each_relation_group` / `for_each_file_relation` / `for_each_file_record` /
   `for_each_dependency`：四次同样的全分片遍历（关系、文件关系、文件记录、依赖各一遍）。
3. `symbol_key_entity_pairs`：一次全表批量扫描（DB 侧，HDD 上 medium 实测 75 秒）。

放大器是分片 LRU：默认只驻留 4 个分片（256MB 上限 rarely 先触发），而 large 有 178 个。
每一遍遍历都把 LRU 冲掉，下一遍 178 个分片**全部重新**读库＋反序列化＋单条重建。
五遍遍历即最多约 890 次分片重建，每次数千实体的单条插入＋富结构 clone。
medium 只有 18 个分片，同样的 5 遍重载只要 90 次小重建，所以只表现为秒级，
large 则是指数级放大的重做（约 10 倍分片数 × 每分片同量工作，另加 HDD 争用）。

为什么是纯 CPU 而非 IO 等待：分片构件读入页缓存后，后续重载几乎不碰磁盘，
时间全花在反序列化、逐实体 clone、按名桶扫描、HashMap 反复重建上。
104 分钟 rchar 停滞、read_bytes 仅 87MB、单核打满、RSS 平坦，与该机制完全吻合。

为什么 bulk 修复没覆盖这里：已落地的批量化（`insert_functions_bulk`、批量符号查询、
frontier 传播）只覆盖了最终合并与 probe 查询；按分片重建（`build_index` 内逐实体路径）
与五遍遍历结构原封未动，是漏掉的一块。

第 2.4 节（内存预算死锁定性）：104 分钟内 RSS 恒定 2.87GB（构建水位约 2GB＋物化中图拷贝，
无泄漏式增长、无锯齿）；load 仅 1.47；iowait 可忽略；进程响应 kill。
内存预算耗尽应表现为换页颠簸或等待驱逐（CPU idle），实测是单核打满计算。
限额机制（分片 LRU、信号量、SQLite cache）均为驱逐/排队语义，无互相等待环。
结论：与内存预算无关，不要调内存参数，不要加内存，不要怀疑泄漏。

## 3. 修改方案

目标：large 物化从“100 分钟以上无产出”降到“分钟级完成”，且 medium 不退化。
按顺序实施，每步独立可验证，任何一步回归即回滚该步：

### 步骤一：物化改为单遍（收益最大，必须做）

现状五遍遍历（实体、关系组、文件关系、文件记录、依赖）各自独立 load 全部分片。
改为单遍遍历分片：每个分片只 load 一次，在同一次访问内把该分片的实体、关系、
文件记录、依赖全部抽出，追加到各暂存区；全部分片走完后再做一次批量合并。
预期效果：分片 load 次数从约 890 次降到 178 次（5 倍），且 LRU 抖动消失
（单遍内每个分片只访问一次，LRU 大小不再影响正确性路径）。

注意：单遍后暂存区峰值约为全量数据的一次拷贝（与现状 `staged` Vec 同量级），
内存上界不变，只是把重复重建换成一次暂存。RSS 预算仍按 3GB 评估。

### 步骤二：分片重建批量化（与现有批量模式一致）

`build_index` 内逐实体 `add_function_with_path` 改为按名分组后批量追加
（复用 `insert_functions_bulk` 的分组模式，注意分片重建是 fresh index，
可直接 extend、无需去重守卫，与现有调用方语义一致）。
`register_symbol_key` 的逐条注册合并为按分片批量注册。
预期效果：每分片重建从“数千次桶扫描”降为“一次分组＋一次追加”，与第三幕的 56 倍同源。

### 步骤三：分片 load 并行化（可选，视前两步后数字决定）

若单遍＋批量化后 large 物化仍超过 10 分钟，再把分片 load 改为有界并发
（复用 pipeline 已有的信号量模式，并发度取 CPU 数一半，上限 8）。
分片之间无依赖，可安全并行；DB 侧读为只读点查，无锁争用。
若前两步已达标，本步骤不做，避免引入并发复杂性。

### 步骤四：删除诊断打点（验证通过后立即执行）

`snapshot_builder.rs` 的 `materialize_stage` 分段打印与 probe 的起止打印
（`materialize_skipped`/`materialize_done_ms`/`query_build_done_ms`/`bm25_probe_start/done`）
是为本次诊断加的临时脚手架。验收标准第 2 条依赖它们定位分段耗时，
因此修复验证完成前保留；验证通过后立即删除，恢复干净树。
永久保留的只有：skip 开关（bench 方法）、preflight/看门狗/严格分级（测试硬化）、
发布子计时与 TSV 列（归因基线）。

### 不做的事项

- 不调大 LRU 默认值：单遍后 LRU 不再是瓶颈，调大只会增加常驻内存，不治本。
- 不加 covering index：pairs 的 HDD 全表读在单遍后仍存在，但只占分钟级；
  若其成为新的主导项再评估，当前不做。
- 不动生产查询路径（分片懒加载）：验证专用问题，不碰在线路径。
- 不加任何兼容层与开关：物化路径无外部契约，直接改本体。

## 4. 验证标准（全部满足才算解决）

1. medium 全链路：墙钟不高于 70 秒；`for_each_entity` 段不高于 3 秒；
   pairs 段不高于 90 秒（HDD 固有下限，不计入回归）。
2. large 不跳过：端到端完成（含 probe），墙钟不高于 40 分钟；
   物化各分段均有打印且单段不高于 15 分钟；峰值 RSS 不高于 4GB；
   `relation_nodes`、`published_snapshot_entries`、`batches` 计数与 skip 版一致。
3. 门禁：`cargo clippy --all-targets --all-features` 无警告，`cargo fmt` 干净，
   lib 单测全过（含新增的批量一致性断言）。
4. query 矩阵 medium：cold p50 波动不超过基线 15%，errors=0。

验证纪律（强制）：devs 只保留唯一结构（已清理），单文件日志，
严格串行（一次只跑一个 cargo），large 只跑一次终验，禁止反复 touch/clean。
