# Toast 通知系统速查

## 概述

Toast 用于展示操作回执与轻量提醒，桌面端出现在右上角，移动端出现在底部居中。页面级错误应使用 `ErrorBanner`，表单与工具行内错误应使用 `InlineError`，不要用 Toast 代替持久错误状态。

## 引入

```typescript
import { toastStore } from '$lib/stores/toast.svelte';
```

## API

### 通用方法

```typescript
toastStore.show('Message here');
toastStore.show('Saved successfully', 'success');
toastStore.show('Error occurred', 'error');
toastStore.show('Warning message', 'warning');
toastStore.show('Information', 'info');
toastStore.show('Brief message', 'info', 2000);
```

### 便捷方法

```typescript
toastStore.success('Operation completed');
toastStore.error('Failed to save changes');
toastStore.warning('Please review your input');
toastStore.info('Processing your request');
```

`duration` 为 `0` 时不会自动关闭；默认 `success/warning/info` 为 5 秒，`error` 为 10 秒。

### 手动关闭

```typescript
toastStore.dismiss('toast-123');
```

## 行为约束

- 同时最多保留 5 条 Toast，超出时移除最早的一条。
- 手动关闭会清理对应定时器。
- 存在错误 Toast 时，容器切换为 `aria-live="assertive"`，其余情况为 `polite`。
- 错误文案应使用 `errorMessage(error, fallback)` 生成，保留后端返回的具体信息。

## 类型与默认时长

| 类型      | 默认时长 | 使用场景       |
| --------- | -------- | -------------- |
| `success` | 5 秒     | 操作成功回执   |
| `error`   | 10 秒    | 操作失败提示   |
| `warning` | 5 秒     | 提醒与注意事项 |
| `info`    | 5 秒     | 一般信息       |
