# 实体查询 API

所有端点均为项目作用域，路径参数为整数 `{project_id}`；`{id}` 为稳定符号 ID 或可解析为唯一符号的名称种子，名称匹配到多个符号时返回 HTTP 409 `AMBIGUOUS_SYMBOL`，`error.details` 为候选数组。成功响应平铺 `relation_epoch`（快照过期时附 `relation_info`），列表端点额外平铺 `page`（`total`/`returned`/`truncated`），不再包含顶层 `success`；失败统一使用 `ErrorResponse` 信封。实体标识为字符串稳定 ID，不含数值 entity id。

## 通用查询参数

`calls`、`callers` 与 `call-chain` 共用 `EntityRelationQuery`：

| 参数 | 类型 | 默认值 | 描述 |
| --- | --- | --- | --- |
| `direction` | string | `out` | 仅 `out`（被调用者）或 `in`（调用者），不再接受 `forward`/`backward`/`up`/`down` |
| `max_depth` | number | 3 | 调用链最大深度，仅 `call-chain` 使用；`calls`/`callers` 忽略 |
| `offset` | number | `0` | 分页偏移 |
| `limit` | number | `20` | 分页大小，范围 `1..=200` |
| `exclude_tests` | boolean | `false` | 排除测试文件中的实体 |
| `directory_prefix` | string | - | 仅保留指定目录前缀下的实体 |
| `excluded_files` | string[] | `[]` | 精确排除的文件路径 |
| `domains` | string[] | 默认调用域 | 粗粒度关系域过滤 |
| `include_external` | boolean | `false` | 是否保留指向项目外部的边 |

`CallChainNode` 字段：`function_id`（字符串或 `null`）、`function_name`、`file_path`（字符串或 `null`）、`is_external`、`depth`、`relation_type`、`call_line`（可为 `null`）。

## GET /api/project/{project_id}/function/{id}

获取函数详细信息，返回 `FunctionDetailResponse`。

```json
{
  "relation_epoch": 7,
  "function": {
    "id": "sym_abc123",
    "name": "parse_file",
    "signature": "fn parse_file(path: &Path) -> Result<ParsedFile>",
    "file_path": "src/parser.rs",
    "start_line": 10,
    "end_line": 25,
    "doc_comment": "Parse a file and extract entities"
  }
}
```

`FunctionInfo` 字段：`id`（string）、`name`、`signature`、`file_path`、`start_line`、`end_line`、`doc_comment`（可空）。

```bash
curl "http://localhost:9000/api/project/1/function/sym_abc123"
```

---

## GET /api/project/{project_id}/function/{id}/calls

获取函数调用的所有函数（被调用者），返回 `FunctionCallsResponse`。

```json
{
  "relation_epoch": 7,
  "function_id": "sym_abc123",
  "function_name": "parse_file",
  "callees": [
    {
      "function_id": "sym_def456",
      "function_name": "read_file",
      "file_path": "src/io.rs",
      "is_external": false,
      "depth": 1,
      "relation_type": "callee",
      "call_line": 12
    }
  ],
  "total": 5,
  "returned": 1,
  "truncated": true
}
```

```bash
curl "http://localhost:9000/api/project/1/function/sym_abc123/calls?limit=20"
```

---

## GET /api/project/{project_id}/function/{id}/callers

获取调用该函数的所有函数（调用者），返回 `FunctionCallersResponse`（字段与 `calls` 对应，`callers` 列表的节点 `relation_type` 为 `caller`）。

```bash
curl "http://localhost:9000/api/project/1/function/sym_abc123/callers?limit=20"
```

---

## GET /api/project/{project_id}/call-chain/{id}

按方向遍历调用链，返回 `CallChainResponse`。

```json
{
  "relation_epoch": 7,
  "function_id": "sym_abc123",
  "function_name": "parse_file",
  "direction": "out",
  "max_depth": 3,
  "total": 2,
  "returned": 2,
  "truncated": false,
  "call_chain": [
    {
      "function_id": "sym_def456",
      "function_name": "read_file",
      "file_path": "src/io.rs",
      "is_external": false,
      "depth": 1,
      "relation_type": "callee",
      "call_line": 12
    }
  ]
}
```

```bash
# 向下追踪被调用者
curl "http://localhost:9000/api/project/1/call-chain/sym_abc123?direction=out&max_depth=3"

# 向上追踪调用者
curl "http://localhost:9000/api/project/1/call-chain/sym_abc123?direction=in&max_depth=3"
```

---

## GET /api/project/{project_id}/call-path

查询两个函数之间的调用路径，返回 `CallPathResponse`。

| 参数 | 类型 | 必填 | 默认值 | 描述 |
| --- | --- | --- | --- | --- |
| `start_id` | string | 是 | - | 起始稳定符号 ID 或名称种子 |
| `end_id` | string | 是 | - | 目标稳定符号 ID 或名称种子 |
| `max_depth` | number | 否 | `10` | 最大搜索深度 |

```json
{
  "relation_epoch": 7,
  "start_function_id": "sym_abc123",
  "end_function_id": "sym_ghi789",
  "path_found": true,
  "path": [
    {
      "function_id": "sym_abc123",
      "function_name": "index_directory",
      "file_path": "src/indexer.rs",
      "is_external": false,
      "depth": 0,
      "relation_type": "start",
      "call_line": null
    }
  ],
  "path_length": 1
}
```

```bash
curl "http://localhost:9000/api/project/1/call-path?start_id=sym_abc123&end_id=sym_ghi789&max_depth=10"
```

---

## GET /api/project/{project_id}/class/{id}/inheritance

获取类的继承关系，返回 `ClassInheritanceResponse`。`base_classes` 与 `derived_classes` 均为 `ClassRelation` 数组，字段为 `class_id`（string）、`class_name`、`file_path`、`depth`。

```json
{
  "relation_epoch": 7,
  "class_id": "sym_cls1",
  "class_name": "Parser",
  "base_classes": [
    {
      "class_id": "sym_cls2",
      "class_name": "BaseParser",
      "file_path": "src/base.rs",
      "depth": 1
    }
  ],
  "derived_classes": []
}
```

```bash
curl "http://localhost:9000/api/project/1/class/sym_cls1/inheritance"
```

---

## GET /api/project/{project_id}/class/{id}/implementations

获取类的实现关系，返回 `ClassImplementationsResponse`。`implemented_interfaces` 为 `InterfaceRelation` 数组（`interface_id`、`interface_name`、`file_path`），`implementing_classes` 为 `ClassRelation` 数组。

```bash
curl "http://localhost:9000/api/project/1/class/sym_cls1/implementations"
```
