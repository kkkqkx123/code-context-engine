# 分词器优先、估算回退：token 计价接线计划

## 1. 背景与现状

系统存在两套互不相关的分词概念，本计划只处理第一套：

- **嵌入计价（LLM BPE tokenizer）**：按嵌入路径的 token 预算计量 chunk
  大小。配置面是模型级的 `token_estimation`（含 tokenizer 后端选择与
  系数覆盖），实例层 `TokenEstimator` 在装配时把已解析的 estimator
  写入进程级全局槽，`estimate_tokens` 与 `ChunkUnit::Tokens` 读该槽。
- **BM25 计价（`MixedTokenizer`）**：按索引分词器产出的位置数计量，
  与索引、查询共用同一分词规则，属于定义口径而非计量代理，始终精
  确，不存在「改用 LLM tokenizer」的问题。本计划不改变其语义。

嵌入侧的现状差距有五处：

1. 真实后端（tiktoken / HF）由可选 feature 控制，当前没有任何 crate
   在依赖 `llm-suite-token` 时启用，显式配置了 tokenizer 也静默降级
   为系数估算。
2. 全局槽在模型配置为「无 token_estimation」时不清除，热切换后残留
   上一个模型的 estimator。
3. 显式配置的 tokenizer 解析失败（缺文件、后端未编译、spec 不合法）
   只记一次警告后降级，配置错误不可见。
4. 分段前缀表硬编码默认系数，与已配置系数和真实 tokenizer 双双不
   一致；正确性靠逐字符精确校正兜底，真实 tokenizer 口径下校正步
   数与每次全量重编码不可控。
5. 若干旁路（预算截断、`find_split_point`）用默认构造的 estimator
   实例，绕过全局与真实 tokenizer；HF 编码失败返回 0 成本，任何上
   限都会误判通过。

## 2. 目标行为

- 显式配置（`kind = tiktoken|hf`）且可解析时，嵌入路径全部计价走真
  实 tokenizer 的编码计数，与 provider 的预算口径一致。
- 未配置、`auto`、`heuristic`、或真实 tokenizer 给不出边界时，走系
  数估算（系数取全局 estimator 的已配置值，无全局时用默认）。
- 显式配置但解析失败时装配快速失败，不再静默降级。
- 分段前缀表与真实计价同口径：有 tokenizer 时用一次编码得到的
  token 结束偏移建表，无 tokenizer 时用 estimator 系数建表；事后精
  确校正保留为边界兜底，正常路径步数为零或常数级。
- BM25 路径语义不变。

## 3. 改动项

### 3.1 启用真实后端并快速失败

在嵌入装配所在 crate 的依赖上启用两个 tokenizer feature，使默认
构建即带真实后端。装配入口在安装全局 estimator 前显式校验：spec
为 `tiktoken`/`hf` 时用受检解析，失败即报错返回；`auto`/`heuristic`
不校验真实后端（本就降级估算）。全局槽改为装配时确定性写入：有
配置装配置、无配置清除，保证热切换无残留。

### 3.2 tokenizer 边界接口

`Tokenizer` trait 增加「token 结束字节偏移」能力，默认实现返回无
结果（调用方回退估算表）。HF 后端从编码结果取偏移区间、过滤特殊
token 的空区间与非单调项；tiktoken 后端由逐 rank 解码字节长累计
得到结束偏移，累计值与原文长度不一致时返回无结果。HF 编码失败改
为回退系数估算，不再返回 0。`TokenEstimator` 暴露边界查询，`find_split_point` 在有 tokenizer 时按 token 边界选取分割点，保证结果在预算内。

### 3.3 前缀表同口径

分段预算层建表时先取全局 estimator：有 tokenizer 边界则按字符逐
个累计已结束 token 数建表；否则用该 estimator 的系数逐字符建表
（CJK 与其他 Unicode 分开取系数，与估算主路径一致），无全局时用
默认系数。原有精确校正保留，但只负责吸收取整与边界差。

### 3.4 旁路统一

预算截断改用全局 estimator（无则默认），使截断的反复重估与最终切
分都遵循同一口径；`find_split_point` 的 tokenizer 分支使摘要与清
洗路径在全局安装后自动受益，不再各自构造默认实例。

## 4. 非目标与遗留登记

- **实例携带 estimator（多 tokenizer 共存）**：全局槽仍是进程级单
  例。同一进程托管多个项目且各自 tokenizer 不同时仍会互相污染；
  该项在前序阶段计划中已登记为数据门控项，本计划只保证单模型装
  配形态下安装/清除确定性，触发条件见那份计划。
- **管线指纹纳入 tokenizer 配置**：单独变更 tokenizer 仍不触发漂移
  重建，与实例携带同批处理。
- **BM25 分词缓存**：`Terms` 校正循环的重复分词是既有性能项，本计
  划不动其语义，仅嵌入表同口径部分顺带覆盖真实 tokenizer 情形。
- **特殊 token 与模板开销**：本地编码不含 instruct 模板开销，由既
  有 decoration/reserve 吸收，不在本计划。

## 5. 验收方式

- 单元测试：真实 tokenizer 的结束偏移单调且末端对齐原文；带
  tokenizer 的 estimator 计数等于直接编码计数；其分割点结果在预算
  内；全局清除后读不到旧 estimator；显式配置缺失文件时装配报错。
- 回归：受影响 crate 的 lib 测试全绿；无全局安装时既有预算属性
  测试（截断/后缀/切分不变量）行为不变。
- 全仓编译在 devs 上以单次日志汇总确认。

## 6. 实施记录

- 后端启用与快速失败：嵌入装配所在 crate 依赖 `llm-suite-token` 时
  启用两个 tokenizer feature；装配入口对显式 `tiktoken`/`hf` 配置做
  受检解析，失败即配置错误返回；无 token_estimation 时清除全局
  estimator，热切换不再残留旧规则。新增装配拒绝测试。
- 边界接口：`Tokenizer` 增加 token 结束偏移能力（默认无结果）；HF
  后端取编码偏移并过滤特殊 token 空区间，编码失败回退系数估算而
  非 0 成本；tiktoken 后端由逐 rank 解码字节长累计得到结束偏移，
  与原文不符时返回无结果。`find_split_point` 有 tokenizer 时按
  token 边界分割。缓存插入改为 insert-if-absent，并行解析同一 spec
  不再竞态覆盖。
- 前缀表同口径：预算建表先取全局 estimator，有真实 tokenizer 时
  按 token 结束偏移累计、无则按该 estimator 系数逐字符加权；精确
  校正保留。
- 旁路统一：预算截断改走全局 estimator；摘要与清洗的四处
  `find_split_point` 调用改走同一已安装 estimator。
- 实例携带与管线指纹仍按第 4 节登记，未在本轮实施。
- 验证（devs，日志归档于远端 `/data/kkkqkx/cce/` 并取回本地
  `.bench_logs/`）：主仓 cce-text/cce-utils/cce-parser/cce-llm-client
  四个 crate 的 lib 测试全绿（合计 1697 项）；llm-suite-token 带双
  feature 测试 62 项全绿，含新增的全局清除、tokenizer 精确计数与
  分割、结束偏移重构原文三项；本轮改动文件无新增警告。
