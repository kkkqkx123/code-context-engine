# 实体搜索 API

## POST /api/search/entities

按实体名称、签名与限定名做子串全文搜索（本地 SQLite FTS5 后端另有前缀等增强语法，但不保证跨后端可移植）。原 `/api/entities/search` 已迁移至搜索家族。

### 请求

**方法**: `POST`

**Content-Type**: `application/json`

```json
{
  "query": "auth",
  "project_id": 1,
  "limit": 20,
  "kinds": ["function"]
}
```

线协议不接受 `project_path`；项目 ID 必填且为正整数。

**请求字段**:

| 字段 | 类型 | 必填 | 描述 |
|-----|------|------|------|
| `query` | string | 是 | 空格分隔的子串词，最多使用前 8 个词，词间按 AND 组合 |
| `project_id` | number | **是** | 项目 ID，必须为正整数 |
| `limit` | number | 否 | 返回结果数量限制，默认 `20`，范围 `1..=100` |
| `kinds` | string[] | 否 | 实体类型过滤数组（如 `["function", "class"]`），空数组表示不过滤 |

### 响应

**Content-Type**: `application/json`

```json
{
  "total": 5,
  "returned": 1,
  "truncated": false,
  "items": [
    {
      "stable_id": "sym_...",
      "name": "authenticate_user",
      "kind": "function",
      "file_id": 456,
      "file_path": "src/auth.rs",
      "signature": "fn authenticate_user(username: &str, password: &str) -> Result<User>",
      "start_line": 10,
      "end_line": 45,
      "depth": 2,
      "parent_id": null,
      "project_id": 1,
      "rank": 1.0
    }
  ],
  "elapsed_ms": 5
}
```

**响应字段**:

| 字段 | 类型 | 描述 |
|-----|------|------|
| `total` | number? | 过滤后分页前总数；后端无法提供时为 `null` |
| `returned` | number | 本次返回条目数 |
| `truncated` | boolean | 结果是否可能被截断 |
| `items` | array | 搜索结果列表 |
| `elapsed_ms` | number | 查询耗时（毫秒） |

**items 字段**:

| 字段 | 类型 | 描述 |
|-----|------|------|
| `stable_id` | string? | 关系快照中的稳定符号 id，可直接传入关系与图接口；无快照时省略 |
| `name` | string | 实体名称 |
| `kind` | string | 实体类型（function, class, module 等） |
| `file_id` | number | 所属文件 ID |
| `file_path` | string? | 项目相对文件路径；文件行缺失时省略 |
| `signature` | string? | 函数/类签名 |
| `start_line` / `end_line` | number? | 1-based 起止行号 |
| `depth` / `parent_id` | number? | AST 深度与父实体内部标识 |
| `project_id` | number | 项目 ID |
| `rank` | number | 相关性排名 |

查询响应不返回数值 entity id，也不带顶层 `success`。

### 示例

```bash
# 搜索包含 "auth" 的实体
curl -X POST "http://localhost:9000/api/search/entities" \
  -H "Content-Type: application/json" \
  -d '{"query": "auth", "project_id": 1, "limit": 10}'

# 限定函数类型
curl -X POST "http://localhost:9000/api/search/entities" \
  -H "Content-Type: application/json" \
  -d '{"query": "test", "project_id": 1, "kinds": ["function"]}'
```

### 使用场景

1. **符号查找**: 快速定位函数、类等实体
2. **自动补全**: IDE 自动补全功能
3. **代码导航**: 获取稳定 id 后跳转到定义与关系视图
4. **实体浏览**: 探索项目中的实体结构
