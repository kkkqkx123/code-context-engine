# 配置重载 API

本文档描述配置重载相关的 API 端点，用于手动触发配置热更新。成功响应不包裹顶层 `success`，失败统一使用 `ErrorResponse` 信封（`success: false` + `error` 对象）。

## POST /api/config/reload

手动触发配置重载。省略 `project_id` 时为全局安全重载：危险配置段变更会被拒绝（返回 400 `INVALID_REQUEST` 并附 `error.details`），安全段推进全局配置版本，使项目注册表缓存的生效配置失效；提供 `project_id` 时仅重载该项目。

### 请求

**方法**: `POST`

**路径**: `/api/config/reload`

**查询参数**:

| 参数 | 类型 | 必填 | 描述 |
| --- | --- | --- | --- |
| `project_id` | number | 否 | 指定要重载的项目 ID；省略时执行全局安全重载 |

**请求体**: 空对象或省略。

### 响应

**成功响应** (HTTP 200，[`ConfigReloadResponse`](../../../crates/app/cce-api/src/models/config.rs))：

```json
{
  "message": "Global configuration reloaded (version 3); project caches invalidated by global version"
}
```

| 字段 | 类型 | 描述 |
| --- | --- | --- |
| `message` | string | 操作说明 |

**失败响应** (HTTP 400 / 500)：

```json
{
  "success": false,
  "error": {
    "code": "INVALID_REQUEST",
    "message": "Global reload refused; restart required for dangerous sections",
    "details": null,
    "field": null,
    "hint": null
  }
}
```

### 示例

**使用 curl**:

```bash
# 全局安全重载
curl -X POST "http://localhost:9000/api/config/reload"

# 重载指定项目
curl -X POST "http://localhost:9000/api/config/reload?project_id=1"
```

**使用 cce-cli**:

```bash
cce config reload --verbose
```

### 使用场景

1. **配置文件修改后**: 手动修改 `config.toml` 等配置文件后，无需重启服务即可生效
2. **动态调整参数**: 运行时调整扫描规则、索引策略、防抖参数等
3. **故障恢复**: 当某些处理器配置异常时，重新加载正确的配置
4. **多环境切换**: 在开发、测试、生产环境之间快速切换配置

### 与其他重载方式的区别

| 重载方式 | 端点 | 作用范围 | 适用场景 |
| --- | --- | --- | --- |
| 全局/按项目配置重载 | `POST /api/config/reload` | 全局安全段或指定项目 | 修改配置文件后刷新生效配置 |
| **项目配置重载** | `POST /api/project/{project_id}/reload` | **单个项目** | **修改项目特定配置（推荐）** |
| 项目配置更新 | `PUT /api/project/{project_id}/config` | 单个项目 + 热重载 | 通过 API 动态更新配置 |
| 文件监控 | `POST /api/project/{project_id}/watch/start` | 自动检测文件变化 | 开发环境实时监控 |

**推荐使用项目配置重载**：系统采用项目级缓存架构，每个项目有独立的 IndexOrchestrator 和 Searcher 实例；调用 `POST /api/project/{project_id}/reload` 会清除该项目的组件缓存，下次访问时重新加载。

### 相关 API

- [POST /api/project/{project_id}/reload](./project-config.md#post-apiprojectproject_idreload) - 重新加载项目配置
- [PUT /api/project/{project_id}/config](./project-config.md#put-apiprojectproject_idconfig) - 更新项目配置并触发热重载
- [POST /api/project/{project_id}/watch/start](./watch.md#post-apiprojectproject_idwatchstart) - 启动文件监控实现自动重载

### 故障排查

**问题**: 返回 `Global reload refused; restart required for dangerous sections`

**原因**: 全局重载检测到危险配置段变更（如存储后端切换）

**解决**: 按提示重启服务，或仅对受影响项目调用按项目重载

**问题**: 重载后配置未生效

**解决**: 确认配置文件路径正确且权限可读；检查项目级缓存是否已失效，必要时调用 `POST /api/project/{project_id}/reload`
