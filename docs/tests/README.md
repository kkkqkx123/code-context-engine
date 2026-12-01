# 性能测试文档索引

本目录收录与性能和恢复相关的测试方向说明，聚焦本地可复现、可度量的开销。测试分层、数据清理与外部服务生命周期的统一规范见 `docs/spec/testing.md`。

## 文档一览

| 文档 | 内容 |
| ---- | ---- |
| `performance_hotspots.md` | 开销较大环节清单，按索引构建、热更新、代码解析、中断恢复、本地检索五类整理，标注关键位置与风险特征 |
| `benchmark_gaps.md` | 需要补充的性能基准测试清单，每个基准说明目的、输入规模、度量指标与通过标准，区分微基准与端到端基准 |
| `performance_benchmark_supplement.md` | 本轮补充方案：完整索引流水线、服务检索矩阵与进程资源指标的落地范围和结果说明 |
| `rss_attribution_plan.md` | RSS 归因与内存上界测试方案：阶段缺口数据、三层归因方法、差分实验矩阵、真实语料选择与通过标准 |
| `hot_update_recovery_workflow.md` | 已有文档，覆盖热更新与断点恢复的功能正确性与回归用例，不含性能断言 |

## 范围说明

- 检索侧仅覆盖本地部分：混合分词、本地全文索引读写、高亮、本地关系图查询、本地元数据查询、结果融合排序、候选截断、词元估算、本地缓存。
- 本目录的方向说明只覆盖本地分支；Qdrant、Elasticsearch、PostgreSQL 的服务级测试与基准按 `docs/spec/testing.md` 执行。远端嵌入与重排模型调用不在性能度量范围内。
- 质量类评测已有独立目录：检索质量矩阵见 `docs/benchmark/design.md`，重排质量见 `docs/benchmark/` 下重排相关文档，本目录只关注耗时、吞吐、内存与扩展性。

## 使用方式

1. 先读 `performance_hotspots.md` 确认待优化环节与度量重点。
2. 再读 `benchmark_gaps.md` 和 `performance_benchmark_supplement.md` 选择要补的基准，按文件中建议的存放位置与运行方式落地。
3. 功能正确性回归仍以 `hot_update_recovery_workflow.md` 为准，性能基准不得与其用例耦合断言。

## 基准存放约定

- 微基准优先放在各归属 crate 的 `benches/` 下，随 crate 演进。
- 工作流级基准放在 `cce-e2e-tests/examples/` 下，复用现有 fixtures 与 Mock 嵌入约定。
- 微基准趋势文件写入各 crate 的 `benches/results/`，工作流趋势文件写入 `cce-e2e-tests/outputs/benchmark/`；两者均追加写入，对比时固定机器、构建模式和输入档位。
