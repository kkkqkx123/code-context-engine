# 前端交互逻辑与页面职责重构方案

## 一、背景与目标

当前前端为 SvelteKit + Svelte 5（Runes）单页应用，采用「路由 → 组件 → 全局 rune store → 类型化 API」分层，四层错误模型、集中轮询、设计令牌体系总体成熟。但在交互逻辑与页面职责上存在若干可改进点：

- 搜索的查询词在「URL、全局 store、输入框」三处不同步，深链与首页发起搜索时可能丢失查询词。
- URL 查询参数同步由多处手写 `window.history` 完成，不响应浏览器前进/后退，行为不一致。
- 项目切换订阅以 `$effect(() => onProjectChange(...))` 形式散落在多个页面，样板重复、易漏。
- 存在仅用于旧书签跳转的冗余路由。
- 前端数据层整体落后于后端已迁移到项目级的 OpenAPI 契约（219 个既有类型错误的根因）。
- 仓库存在若干预存工程问题（命令面板样式违规、单元测试运行器不兼容、零散 lint 错误）。

本方案的目标：统一交互机制、修复搜索一致性缺陷、清理冗余，并把前端完整迁移到当前后端契约，使全部既有校验归零或通过。

## 二、设计原则

- 遵循仓库规范：开发期无需向后兼容，优先长期可维护性；代码与注释用英文，文档用中文；不新增与设计令牌冲突的样式，不重定义全局类。
- 以「纯重构」为主、以「小步行为修复」为辅：每一阶段都应保持可独立验证、可回退。
- 状态归属清晰：可跨页复用或需跨页失效的状态入 store；纯页面内表单态留在页面。
- URL 作为可分享状态的第一来源，读写集中到统一工具，禁止各页各自操作 `window.history`。
- 生成的 `schema.d.ts` 是前后端之间的唯一契约事实源；前端不私设信封与包装类型。

## 三、实施阶段

### 阶段 1　统一项目切换副作用

- 目标：消除各页重复的 `$effect(() => onProjectChange(handler))` 样板，避免遗漏与写法不一。
- 做法：新增一个组件级组合函数，内部注册并在销毁时注销「项目切换」回调，页面在顶层同步调用即可。
- 涉及：新增 `src/lib/utils/project-change.svelte.ts`；改造 `routes/graph/+page.svelte`、`routes/entities/[id]/+page.svelte`、`routes/config/+page.svelte`、`routes/metrics/+page.svelte`、`lib/components/index/IndexMaintenance.svelte`、`lib/components/entities/EntitySearchView.svelte`。
- 验收：行为与改造前一致（切项目后仍清空并重取）。

### 阶段 2　统一 URL 查询参数工具

- 目标：把分散的 `new SvelteURLSearchParams(window.location.search)` 读取与 `window.history.replaceState` 写入收敛到单一工具。
- 做法：提供「读取当前查询参数」「读取单个参数」「以给定参数原地替换地址栏」等纯函数；页面只声明自己要持久化的键。
- 涉及：新增 `src/lib/utils/url-state.ts`；改造搜索 store 的地址同步、搜索页视图切换、图谱页 seed 同步、实体搜索视图地址同步。
- 验收：地址栏内容与改造前等价；分享/刷新可复现。

### 阶段 3　修复搜索查询词一致性

- 目标：使「URL 中的查询词、store 中的查询词、输入框显示值」三者一致。
- 做法：输入框直接绑定 store 的响应式查询字段；搜索页以 SvelteKit 的响应式 `page` 为来源读取地址栏查询词，变化时触发检索；store 自身的地址写入使用历史替换（不驱动 `page`），从而避免循环，并让浏览器前进/后退可驱动视图与结果。
- 涉及：`lib/components/search/SearchInput.svelte`、`routes/search/+page.svelte`、`lib/stores/search.svelte.ts`。
- 验收：从首页或外部带查询词进入搜索页能正确检索并回显；前进/后退能驱动视图与结果。

### 阶段 4　清理冗余重定向路由

- 目标：移除仅为旧书签保留的重定向页，减少噪音。
- 做法：删除转发到查询工作台与项目工作台的冗余入口页；确认站内无指向这些路径的链接后删除，并同步更新路由存在性单元测试的断言清单。
- 涉及：删除 `routes/entities/+page.svelte`、`routes/index/+page.svelte`；更新 `tests/routes.test.mjs` 的关键页面清单。
- 验收：站内导航无断链；实体详情 `/entities/[id]` 仍可用。

### 阶段 5　OpenAPI 刷新与完整契约迁移

- 目标：使前端数据层与后端 OpenAPI 契约完全一致，消除全部既有类型错误。
- 做法：
  1. 安装 Rust 工具链（rustup，TUNA 镜像），配置 crates 镜像后编译 `cce-server`；
  2. 以 `CCE_REFRESH_OPENAPI=1` 运行快照测试刷新 `tools/openapi-codegen/openapi.json`（刷新结果与提交版一致，证明后端代码与契约同步，无需改后端）；
  3. `npm run gen` 重生成 `schema.d.ts`（与提交版一致）；
  4. 按契约整体迁移前端：API 层全部改为项目级路径与正确请求/响应类型；删除已废弃的 `{success, result, error}` 工具信封；组件、store、页面与 preview mock 适配新字段（`project_id`、`entities`、`caller_stable_id`、`call_line`、三值查询类型、必填 `max_depth`/`is_external` 等）；
  5. 同步更新断言旧契约的单元测试断言。
- 涉及：`tools/openapi-codegen/openapi.json`、`frontend/src/lib/api/schema.d.ts`、`frontend/src/lib/api/*`、stores、组件、页面、`preview/mock/*`、`tests/*`。
- 验收：`npm run check` 类型错误归零；契约、样式、单测全部通过。

### 附：预存工程问题修复

- `CommandPalette.svelte` 四处样式违规（600 字重、scoped kbd、`outline: none`、裸输入框）修复，样式检查全绿。
- `tests/error-classification.test.mjs` 因 Node 直接导入 `.ts` 失败：测试脚本改用 `--experimental-strip-types`。
- 零散 lint 错误（`loaded` 冗余赋值、未使用导入）清理，全仓 `eslint` 归零。

## 四、本次不纳入的后续项

- 图谱页进一步拆分（影响分析、模块关系独立成面板/子路由）。
- 全面统一状态层（为配置、摘要、指标历史、运维等页面建立页面级控制器或 store）。
- 合并「死信 / 重试队列」的重复语义与入口。
- 项目元数据、清除索引等重复入口的收敛（涉及产品交互取舍）。
- 导航分组重排、索引进度真实化（需后端配合）。
- 拆分根布局（`+layout.svelte`）：侧栏/顶栏与祖先选择器及响应式断点强耦合，建议单独立项并配合浏览器验证后再拆。
- 更新已过时的后端-前端对照分析文档。

## 五、验证方式

- 类型检查：`npm run check` → **0 errors**（34 条 svelte a11y 警告为仓库既有）。
- 样式合规：`npm run check:style` / `check:tokens` / `check:breakpoints` 全部通过。
- 接口契约：`npm run contract:check`（88 条路径匹配）。
- 静态检查：`npm run lint` 全仓 0 问题。
- 单元测试：`npm test` 38/38 通过。

## 六、交付

完成全部阶段并通过上述检查后，基于 git 工作区差异（相对原始 HEAD）生成 patch 文件，便于应用到本地仓库。
