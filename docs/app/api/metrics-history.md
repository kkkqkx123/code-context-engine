# 指标历史管理 API

成功响应不包裹顶层 `success`，失败统一使用 `ErrorResponse` 信封。项目过滤仅接受整数 `project_id`；线协议不接受 `project_path`。

## GET /api/metrics/history

查询历史聚合指标数据，支持时间范围、指标名称、项目 ID 与操作类型过滤，返回 `MetricsHistoryResponse`（平铺分页元信息 `total`/`returned`/`truncated` 与 `items`）。

### 请求

**方法**: `GET`

**查询参数**:

| 参数 | 类型 | 必填 | 描述 |
| --- | --- | --- | --- |
| `from` | string | 是 | 开始时间（RFC 3339） |
| `to` | string | 是 | 结束时间（RFC 3339） |
| `metric` | string | 否 | 指标名称过滤 |
| `project_id` | number | 否 | 项目 ID 过滤 |
| `operation_type` | string | 否 | 操作类型过滤（如 `index`、`query`、`embed`） |

### 响应

```json
{
  "total": 1,
  "returned": 1,
  "truncated": false,
  "items": [
    {
      "timestamp": "2024-01-15T10:30:00Z",
      "metric_name": "request_count",
      "metric_type": "counter",
      "labels_json": null,
      "count": 100,
      "avg": 25.5,
      "median": 20.0,
      "max": 150.0,
      "p90": 45.0,
      "p99": 80.0,
      "project_id": 1,
      "operation_type": "query"
    }
  ]
}
```

`items` 元素为 `AggregatedMetric`：`timestamp`、`metric_name`、`metric_type`、`labels_json`（可空）、`count`、`avg`（可空）、`median`（可空）、`max`（可空）、`p90`（可空）、`p99`（可空）、`project_id`（可空）、`operation_type`（可空）。

### 示例

```bash
# 查询过去 1 小时的查询延迟指标
curl "http://localhost:9000/api/metrics/history?from=2024-01-15T09:00:00Z&to=2024-01-15T10:00:00Z&metric=query_execution_latency_ms"

# 查询特定项目的索引操作
curl "http://localhost:9000/api/metrics/history?from=2024-01-15T00:00:00Z&to=2024-01-15T23:59:59Z&project_id=1&operation_type=index"
```

### 使用场景

1. **性能趋势分析**: 查看指标随时间的变化趋势
2. **问题诊断**: 定位特定时间段的问题
3. **容量规划**: 基于历史数据进行资源规划
4. **SLA监控**: 验证服务级别协议达成情况

---

## DELETE /api/metrics/cleanup

清理历史聚合指标数据，支持全量清理或按时间清理，返回 `MetricsCleanupResponse`。

### 请求

**方法**: `DELETE`

**查询参数**:

| 参数 | 类型 | 必填 | 描述 |
| --- | --- | --- | --- |
| `all` | boolean | 条件必填 | 删除所有记录（与 `before` 二选一） |
| `before` | string | 条件必填 | 删除此时间之前的记录（RFC 3339） |

### 响应

```json
{
  "deleted_count": 1500
}
```

### 示例

```bash
# 清理 7 天前的数据
curl -X DELETE "http://localhost:9000/api/metrics/cleanup?before=2024-01-08T00:00:00Z"

# 清理所有历史数据
curl -X DELETE "http://localhost:9000/api/metrics/cleanup?all=true"
```

### 使用场景

1. **存储空间管理**: 定期清理旧数据释放存储空间
2. **数据保留策略**: 实现自动化的数据保留策略
3. **测试环境清理**: 测试后清理测试数据
4. **合规性要求**: 满足数据保留期限的合规要求
