# 全局配置参考

## 概述

全局配置文件 (`config.toml`) 定义了 Code Context Engine 的核心服务配置，包括服务器、数据库、嵌入模型、LLM 等基础设施设置。这些配置通常在整个系统中共享，不应频繁更改。

**配置文件位置**: 项目根目录的 `config.toml`

## 配置结构

```toml
[server]              # 服务器配置
[database]            # 数据库配置（向量后端二选一，默认本地；另含 SQLite, BM25）
[embedder]            # 嵌入模型配置
[llm]                 # LLM 配置
[logger]              # 日志配置
[scanner]             # 文件扫描配置
[grouper]             # 实体分组配置
[orchestrator]        # 编排器配置
[relation]            # 关系索引配置
[ast_to_nl]           # AST 转自然语言配置
[summary]             # 摘要生成配置
[export]              # 导出配置
```

## 出口代理配置

模型提供者的出站代理。代理按「用到哪一级，就配在哪一级」逐级收窄影响范围，没有全局开关：需要整体走代理用环境变量即可，配置文件只描述精确的例外与精确的目标。

```toml
[llm.providers.siliconflow]
base_url = "https://api.siliconflow.cn/v1"
proxy_url = "http://127.0.0.1:7890"      # 该提供者所有请求走代理

[llm.embedding_models.proxied-embed]
provider_id = "siliconflow"
proxy_url = "http://127.0.0.1:7890"      # 只有这一个模型走代理，同提供者的其他模型不受影响
```

**优先级**：模型自身的 `proxy_url` > 所属提供者的 `proxy_url` > 直连。项目级配置不改写代理。

**支持的形式**：`http`、`https`、`socks4`、`socks4a`、`socks5`、`socks5h`；代理地址中的用户凭证不会出现在日志与错误信息里。

**环境变量代理**：标准环境变量 `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` 与 `NO_PROXY` 始终生效（HTTP 客户端默认读取），配置的代理优先于环境代理。因此「整个部署走代理、个别提供者直连」应通过在提供者/模型上不配置代理并由 `NO_PROXY` 覆盖，或反向用配置精确指定哪些模型走代理来实现。

## 服务器配置

```toml
[server]
host = "0.0.0.0"     # 服务器监听地址
port = 9000          # 服务器端口 (1-65535)
```

### 环境变量覆盖

- `CCE_SERVER_HOST`: 覆盖 host
- `CCE_SERVER_PORT`: 覆盖 port

## 数据库配置

### 向量后端选择

```toml
[database]
vector_backend = "local"                # 向量后端: local（默认，内嵌引擎，零外部依赖）, qdrant（远程服务，大规模场景）
```

切换后端视为重建索引：旧后端数据不迁移，需走全量重建流程重新生成。本地模式下 `database.qdrant.*` 配置被忽略，校验会给出明确提示。

### 本地向量引擎（默认）

```toml
[database.vector_local]
data_dir = ""                           # 数据目录（mmap 文件与 WAL）；为空时取 SQLite 文件所在目录下的 vectors 子目录
vector_size = 1024                      # 向量维度（必须与嵌入模型匹配）
distance_metric = "cosine"              # 距离度量: cosine, euclid, dot
hnsw_m = 16                             # HNSW 图连接度（可选，缺省用引擎默认值）
hnsw_ef_construct = 200                 # HNSW 构建候选数（可选）
hnsw_ef_search = 100                    # HNSW 查询候选数（可选）
full_scan_threshold = 10000             # 精确扫描转 HNSW 的活跃点数阈值（可选）
memory_placement = "cached"             # cold/cached（可选）：cold 打开时不预触向量文件、按需调页；建集时生效，变更需重建
memory_budget_bytes = 0                 # 集合字节预算（可选）：自动预算开启且为 0 时按有效内存上限的 1/4 推导（上限 4 GiB）；显式正数直接生效；关闭自动预算后 0 表示不设配额。80% 软配额告警、100% 硬配额拒写；按准入高水位估算（含 churn 新槽位），需预留余量，不是 RSS 承诺
auto_memory_budget = true               # 自动预算开关（默认 true）：开启时零值预算在引擎装配阶段按有效内存上限推导；关闭后零值保持显式不限
storage_build_memory_budget_bytes = 0   # 构建期瞬时内存预算（可选）：自动预算开启且为 0 时按有效内存上限的 1/8 推导（上限 2 GiB）；关闭自动预算后 0 保持引擎默认不限。超预算跳过图/量化构建，保留精确扫描服务
quantization_oversampling = 2.0         # 量化候选放大倍数（可选）：仅量化启用时有效，重排恒开
```

量化档位在 `[database.vector_local.quantization]` 子表声明（`type = "scalar" | "product" | "binary" | "disabled"`）：本地分支标量仅支持 int8（int16 为 Qdrant 专属，本地校验拒绝）、乘积压缩比最高 x64、二值 1 bit/维。量化与布局、配额同属建集配置，与既有集合不一致时启动显式报错要求全量重建；原始 f32 向量在量化后仍保留供精确重排，量化收益主要来自 cold 布局下码与原向量的按需触页。每点足迹估算以引擎准入估算为准（向量列容量 + payload 页 + 图节点 `(64 + (2m+1)·4)` 字节/点 + 量化码 + WAL），开库日志按同一口径输出。

HNSW 参数全部可选，不填即用引擎默认值；`vector_size` 与所选嵌入模型的输出维度不一致时启动即报错。

### Qdrant 向量数据库（远程可选）

仅当 `vector_backend = "qdrant"` 时生效，大规模与高负载场景使用，保留子进程管理、熔断与重试能力。

```toml
[database.qdrant]
url = "http://localhost:6333"         # Qdrant 服务器 URL
api_key = ""                          # API 密钥（可选，支持 ${ENV_VAR} 占位符）
vector_size = 1024                    # 向量维度（必须与嵌入模型匹配）
distance_metric = "cosine"            # 距离度量: cosine, euclid, dot
timeout_ms = 30000                    # 请求超时时间（毫秒）
max_retries = 3                       # 最大重试次数
retry_delay_ms = 1000                 # 重试延迟（毫秒）
enabled = true                        # 是否启用 Qdrant
preset = "medium"                     # 集合预设: tiny, small, medium, large
```

#### 集合预设说明

| 预设 | 适用场景 | 向量数量范围 | HNSW |
|------|---------|------------|------|
| tiny | 测试/小型项目 | ≤ 2,000 | 禁用 |
| small | 小型项目 | 2,000 - 10,000 | 启用 |
| medium | 中型项目 | 10,000 - 100,000 | 启用 |
| large | 大型项目 | > 100,000 | 启用（优化） |

#### 环境变量覆盖

- `CCE_DB_QDRANT_URL`: 覆盖 url
- `CCE_DB_QDRANT_API_KEY`: 覆盖 api_key

### SQLite 元数据数据库

```toml
[database.sqlite]
path = "metadata.db"                  # 数据库文件路径
enable_wal = true                     # 启用 WAL 模式（提高并发性能）
enable_fk = true                      # 启用外键约束
synchronous = "NORMAL"                # 同步模式: OFF, NORMAL, FULL, EXTRA
cache_size = -64000                   # 缓存大小（KB），负数表示 KB，正数表示页数
busy_timeout_ms = 5000               # 锁等待超时时间（毫秒）
temp_store = "FILE"                   # 临时存储位置: DEFAULT, FILE, MEMORY
mmap_size = 268435456                 # 写连接内存映射 I/O 大小（字节），0 表示禁用
read_cache_size = -8192               # 只读连接页缓存（KB，负数表示 KB，正数表示页数），默认 8MB
read_mmap_size = 0                    # 只读连接内存映射 I/O 大小（字节），0 表示禁用，默认禁用
max_project_clients = 8               # 缓存的项目 SQLite 客户端数上限，0 表示不限
```

#### 同步模式说明

| 模式 | 安全性 | 性能 | 推荐场景 |
|------|-------|------|---------|
| OFF | 低 | 最高 | 开发/测试环境 |
| NORMAL | 中 | 高 | **WAL 模式下的推荐设置** |
| FULL | 高 | 中 | 需要强一致性的生产环境 |
| EXTRA | 最高 | 最低 | 极端数据安全要求 |

#### 环境变量覆盖

- `CCE_DB_SQLITE_PATH`: 覆盖 path
- `CCE_DB_SQLITE_SYNC`: 覆盖 synchronous
- `CCE_DB_SQLITE_CACHE_SIZE`: 覆盖 cache_size
- `CCE_DB_SQLITE_BUSY_TIMEOUT`: 覆盖 busy_timeout_ms
- `CCE_DB_SQLITE_TEMP_STORE`: 覆盖 temp_store
- `CCE_DB_SQLITE_MMAP_SIZE`: 覆盖 mmap_size
- `CCE_DB_SQLITE_READ_CACHE_SIZE`: 覆盖 read_cache_size
- `CCE_DB_SQLITE_READ_MMAP_SIZE`: 覆盖 read_mmap_size
- `CCE_DB_SQLITE_MAX_PROJECT_CLIENTS`: 覆盖 max_project_clients
- `CCE_MEMORY_PRESET`: 选择内存预设（balanced / low_memory / high_throughput）

### BM25 全文检索

```toml
[database.bm25]
enabled = true                        # 是否启用 BM25 索引
endpoint = "http://localhost:50051"   # gRPC 端点
index_name = "code_index"             # 默认索引名称
timeout_ms = 5000                     # 连接超时（毫秒）
max_retries = 3                       # 最大重试次数
retry_delay_ms = 100                  # 重试延迟（毫秒）

# BM25 算法参数（针对代码搜索优化）
[database.bm25.algorithm]
k1 = 1.8                              # 词频饱和参数（范围: 1.0-2.0）
b = 0.4                               # 文档长度归一化参数（范围: 0.0-1.0）

# 字段权重
[database.bm25.field_weights]
title = 3.0                           # 标题字段权重（实体名称 - 最高优先级）
content = 1.0                         # 内容字段权重（描述 - 基准）
keywords = 2.0                        # 关键词字段权重（提取的术语 - 高优先级）

# 搜索行为配置
[database.bm25.search]
default_limit = 10                    # 默认结果数量限制
max_limit = 100                       # 最大结果数量限制

# 索引管理器配置
[database.bm25.index_manager]
writer_memory_budget = 50000000       # 写入器内存预算（字节，默认 50MB）
reader_cache_enabled = true           # 启用读取器缓存
reload_policy = "on_commit_with_delay" # 重新加载策略: on_commit, on_commit_with_delay, manual

[database.bm25.index_manager.algorithm]
k1 = 1.2                              # 索引管理器的 k1 参数
b = 0.75                              # 索引管理器的 b 参数
```

#### 派生缓存配置

```toml
[cache.chunk]
max_entries = 100                     # 分块缓存条目数（0 禁用）
max_bytes = 33554432                  # 分块缓存字节上限（0 不限字节）

[cache.query_result]
max_entries = 1000                    # 查询结果缓存条目上限
max_bytes = 67108864                  # 查询结果缓存字节上限（0 不限字节，与条目数取严）

[cache.query_embedding]
max_entries = 512                     # 查询嵌入缓存条目上限
max_bytes = 8388608                   # 查询嵌入缓存字节上限（0 仅按条目限）

[cache.engine]
max_projects = 16                     # 每类引擎项目缓存驻留项目数（0 不限，上限 4096）
max_total_bytes = 0                   # 全部驻留项目的 chunk/查询结果/关系分片缓存字节总量（0 不启用；默认按有效内存上限的 1/4 推导，上限 2 GiB）；缩放与汇总均按关系分片的两份物化计入
```

#### 内存控制与预算检查

宿主内存推导统一使用**有效内存上限**：取宿主机 `/proc/meminfo` 的 `MemTotal` 与进程可见 cgroup 限额（v2 `memory.max` / v1 `memory.limit_in_bytes`，沿 cgroup 路径逐级取最小）中的较小值；两者均不可读时回退为关闭语义。

```toml
[orchestrator.batch]
arena_trim_rss_threshold_kb = 0       # 匿名（堆）驻留阈值（KiB，0 关闭）：默认有效上限的 1/4，上限 2 GiB；文件后备页不计入判定；与 rss_ceiling_kb 同时非零时必须低于后者，否则配置校验报错
rss_ceiling_kb = 0                    # 匿名（堆）驻留上限（KiB，0 关闭）：默认有效上限的 1/2，上限 8 GiB；命中后回收、告警并将后续并发折半，压力回落后逐次观察恢复一级
```

- 压力档位为进程级共享：批间隙、批内波次间隙、热更新波次间隙、关系最终化与索引收尾的条件回收都会更新档位，后续波次与并发任务按当前档位折半有效并发（下限 1）；单个波次的批次仍只观察一次，保持每批一次升级/恢复的节奏。
- 引擎启动时汇总当前配置的匿名内存预算（缓存总量、SQLite 项目客户端页缓存、本地向量预算、关系分片 LRU 两份物化、本地 BM25 写入器预算），总和超过有效内存上限会打印告警并列出各分量与无上限分量。
- 有效内存上限不可读或阈值均为零时，启动日志会显式提示分配器治理未启用。
- 内存预设（`memory_preset` / `CCE_MEMORY_PRESET`）在配置文件解析之后覆盖容量相关段；若需在文件中逐项调优，请移除该字段，只有 `CCE_*` 环境变量在预设之后仍可覆盖。
- 指标新增 `process_anon_rss_bytes`、`process_file_rss_bytes`、`system_memory_limit_bytes`，健康摘要同步暴露。

#### BM25 参数调优指南

**k1 参数**（词频饱和度）:
- **较低值 (1.0-1.4)**: 适合通用文本搜索，快速饱和
- **较高值 (1.6-2.0)**: 适合代码搜索，强调精确标识符匹配
- **推荐**: 代码搜索使用 1.8

**b 参数**（文档长度归一化）:
- **较低值 (0.3-0.5)**: 减少对短文档的惩罚，适合代码实体
- **较高值 (0.6-0.9)**: 更强的长度归一化，适合长文档
- **推荐**: 代码搜索使用 0.4

## 嵌入模型配置

### 多提供者架构

```toml
[embedder]
default_model = "text-embedding-3-small"  # 默认使用的模型名称

# 提供者定义（连接信息）
[embedder.providers.openai]
base_url = "https://api.openai.com/v1"
api_keys = ["${EMB_API_KEY_OPENAI}"]      # 支持环境变量占位符
provider_type = "remote"                  # local 或 remote
timeout_secs = 30                         # 请求超时（秒）
max_retries = 3                           # 最大重试次数
retry_delay_ms = 1000                     # 重试延迟（毫秒）
proxy_url = ""                            # 代理 URL（可选）

[embedder.providers.ollama]
base_url = "http://localhost:11434/v1"
api_keys = []                             # 本地服务可使用空数组
provider_type = "local"
timeout_secs = 60
max_retries = 5
retry_delay_ms = 2000

# 模型定义（元数据）
[embedder.models.text-embedding-3-small]
vector_dimension = 1536                   # 向量维度（必须与实际模型匹配）
provider_id = "openai"                    # 引用提供者 ID
api_model_name = "text-embedding-3-small" # API 模型名称（可选）
max_batch_tokens = 8192                   # 每批次最大 token 数
max_item_tokens = 8191                    # 单个文本项最大 token 数

# 预处理器配置
[embedder.models.text-embedding-3-small.preprocessor]
prefix = ""                               # 文本前缀
template = ""                             # 文本模板

# BGE-M3 模型示例
[embedder.models.bge-m3]
vector_dimension = 1024
provider_id = "ollama"
api_model_name = "bge-m3"
```

### 环境变量占位符

在配置中使用 `${VAR_NAME}` 语法引用环境变量：

```toml
[embedder.providers.openai]
api_keys = ["${EMB_API_KEY_OPENAI}"]
```

系统会在启动时自动解析这些占位符。如果环境变量未设置，占位符将保持原样。

### 从文件加载 API 密钥

```toml
[embedder.providers.openai]
api_key_file = "/run/secrets/embedder_api_key"
```

这适用于 Docker Secrets 或其他密钥管理系统。

## LLM 配置

### 多提供者架构

```toml
[llm]
enabled = false                           # 是否启用 LLM 功能

# 多提供者设置
[llm.multi]
strategy = "round_robin"                  # 选择策略: round_robin, random, priority
max_retries = 3                           # 最大重试次数

# 健康检查配置
[llm.health]
enabled = true                            # 启用健康检查
interval_secs = 60                        # 检查间隔（秒）
timeout_secs = 10                         # 检查超时（秒）

# 提供者定义（以 id 作为键）
[llm.providers.openai-gpt4]
name = "OpenAI GPT-4"                     # 显示名称
provider_type = "remote"                  # local 或 remote
base_url = "https://api.openai.com/v1"
api_keys = ["${LLM_API_KEY_OPENAI}"]      # API 密钥
timeout_secs = 30                         # 请求超时（秒）
max_retries = 3                           # 最大重试次数
retry_delay_ms = 1000                     # 重试延迟（毫秒）
rate_limit = 600                          # 每分钟最大请求数（0 = 不限速，同上游共享；burst = ceil(rate/60)）
# proxy_url = "http://127.0.0.1:7890"     # 该提供者的出站代理；模型可用同名配置覆盖
# no_proxy = ["localhost"]                # 绕过代理的主机列表

[llm.providers.openai-gpt4.circuit_breaker] # 熔断器配置（默认全启用）
enabled = true                            # 是否启用熔断（默认 true）
min_samples = 10                          # 滑动窗口最小样本数（默认 10）
failure_ratio = 0.5                       # 失败率阈值 0.0-1.0（默认 0.5）
open_duration_ms = 60000                  # 熔断开启时长毫秒（默认 60000）
half_open_probes = 1                      # 半开探测数（默认 1）

[llm.providers.ollama-local]
name = "Ollama Local"
provider_type = "local"
base_url = "http://localhost:11434/v1"
api_keys = []                             # 本地服务可留空
timeout_secs = 60
max_retries = 5
retry_delay_ms = 2000
rate_limit = 0                            # 本地服务通常不限速
```

`rate_limit` 使用按 `base_url::provider_id` 共享的令牌桶：`600/min` 等于 10 rps、burst 10，
令牌耗尽时单次请求最多等待约 100 ms。索引与交互查询共用同一桶，chat、embedding 与 rerank
也会互相占用预算；交互查询的延迟 SLA 必须把该等待计入。本地 provider 保留默认值时会在配置
解析阶段自动转为 0；离线测试与基准环境应显式配置 `rate_limit = 0`。

### 熔断器（circuit_breaker）

熔断器与限速器共享同一上游粒度（按 `base_url`）：同一上游的所有模型客户端（embedding / chat / rerank）共用同一个熔断器。计入熔断的失败包括 HTTP 5xx/网络错误、超时和无效响应；429 限流、鉴权、模型不存在等错误不计入。

- `min_samples`：滑动窗口最小样本数（默认 10）。
- `failure_ratio`：失败率阈值 0.0-1.0（默认 0.5）。
- `open_duration_ms`：熔断开启时长毫秒（默认 60000）。
- `half_open_probes`：半开探测数（默认 1）。
- 多个提供者引用同一 `base_url` 时，首个注册的熔断配置生效。

### 提供者代理

`[llm.providers.<id>].proxy_url` 让该提供者的全部请求（embedding / chat / rerank）走代理。某个模型需要单独不同的代理时，用模型自己的 `proxy_url` 覆盖，详见 [出口代理配置](#出口代理配置)。

### 选择策略

| 策略 | 说明 | 适用场景 |
|------|------|---------|
| round_robin | 轮询选择 | 负载均衡 |
| random | 随机选择 | 分散负载 |
| priority | 优先级选择 | 主备切换 |

## 日志配置

```toml
[logger]
level = "info"                            # 日志级别: trace, debug, info, warn, error
output = "stdout"                         # 输出目标: stdout, stderr, file
format = "pretty"                         # 输出格式: pretty, compact, json
file = ""                                 # 日志文件路径（当 output="file" 时必需）
```

### 环境变量覆盖

- `CCE_LOG_LEVEL`: 覆盖 level
- `CCE_LOG_OUTPUT`: 覆盖 output
- `CCE_LOG_FORMAT`: 覆盖 format
- `CCE_LOG_FILE`: 覆盖 file

## 摘要生成配置

`[summary]` 用于控制文件摘要的生成策略和长度限制。当前只支持少量可调字段，项目级配置也可以覆盖这些值。

```toml
[summary]
strategy = "auto"          # auto, rule_based, model_enhanced, minimal
max_summary_length = 2000  # 最大摘要长度（tokens）
max_entities = 10          # 摘要中最多抽取的实体数
max_imports = 10           # 摘要中最多保留的导入数
max_concurrent = 5         # 模型摘要请求的最大并发数
```

- `strategy`：决定摘要使用规则生成、模型增强还是最小输出策略。
- `max_summary_length`：对最终摘要做长度截断。
- `max_entities`：控制摘要里保留的主实体数量。
- `max_concurrent`：限制同时执行的模型摘要请求数量，最小有效值为 1。
- `max_imports`：控制摘要里保留的导入数量。

## 其他模块配置

以下模块的配置也可以在全局配置文件中设置，但通常建议在项目级配置中自定义：

- **[scanner](#)**: 文件扫描配置
- **[grouper](#)**: 实体分组配置
- **[orchestrator](#)**: 编排器配置
- **[relation](#)**: 关系索引配置
- **[ast_to_nl](#)**: AST 转自然语言配置
- **[summary](#)**: 摘要生成配置
- **[export](#)**: 导出配置

详细配置请参考 [项目级配置参考](./project-config-reference.md)。

## 配置验证

系统在启动时会自动验证配置：

1. **依赖关系检查**: 如果启用了某个功能，其依赖的功能也会自动启用
2. **值范围验证**: 配置值必须在有效范围内
3. **必填字段检查**: 必须提供必要的配置项

### 常见配置警告

| 警告 | 原因 | 解决方案 |
|------|------|----------|
| `store_vectors=true` 但 `qdrant.enabled=false` | 向量存储未启用 | 设置 `database.qdrant.enabled = true` |
| `store_bm25=true` 但 `bm25.enabled=false` | BM25 索引未启用 | 设置 `database.bm25.enabled = true` |
| `llm.enabled=true` 但无提供者配置 | LLM 配置不完整 | 至少配置一个 LLM 提供者 |
| `logger.output=file` 但 `file` 为空 | 日志文件路径未指定 | 设置 `logger.file` |

## 最佳实践

### 1. 使用环境变量管理敏感信息

```toml
[embedder.providers.openai]
api_keys = ["${EMB_API_KEY_OPENAI}"]

[database.qdrant]
api_key = "${DB_QDRANT_API_KEY}"
```

在 `.env` 文件中设置：

```bash
EMB_API_KEY_OPENAI=sk-xxx
DB_QDRANT_API_KEY=qdrant-api-key
```

### 2. 根据项目规模选择合适的预设

```toml
# 小型项目 (< 10,000 文件)
[database.qdrant]
preset = "small"

# 中型项目 (10,000 - 100,000 文件)
[database.qdrant]
preset = "medium"

# 大型项目 (> 100,000 文件)
[database.qdrant]
preset = "large"
```

### 3. 优化 SQLite 性能

```toml
[database.sqlite]
enable_wal = true              # 启用 WAL 模式
synchronous = "NORMAL"         # WAL 模式下推荐 NORMAL
cache_size = -64000            # 64MB 缓存
temp_store = "FILE"            # 临时数据落盘，避免内存无界增长
mmap_size = 268435456          # 256MB 内存映射
max_project_clients = 8        # 项目客户端缓存上限
```

### 4. 配置多个 LLM 提供者以实现高可用

```toml
[[llm.providers]]
id = "primary"
base_url = "https://api.openai.com/v1"
# ...

[[llm.providers]]
id = "backup"
base_url = "https://api.anthropic.com/v1"
# ...

[llm.multi]
strategy = "priority"          # 优先使用 primary，失败时切换到 backup
```

## 相关文档

- [项目级配置参考](./project-config-reference.md)
- [环境变量配置参考](./env-config-reference.md)
