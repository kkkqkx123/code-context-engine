# design/

本目录存放 Web 端与桌面端共用的设计 token 数据文件。

## `tokens.json`

`tokens.json` 是 `frontend/src/app.css` 与桌面端（`crates/app/cce-desktop`）之间共享的设计 token
单一数据源，**不是设计稿或原型残留，不能删除**。

实际使用位置：

- 桌面客户端编译期嵌入：`crates/app/cce-desktop/src/design_tokens.rs`
  桌面端的主题、颜色、字号、间距等都从该文件读取。
- 前端同步检查：`frontend/scripts/check-design-tokens.mjs`
  作为 `npm run check:tokens` / `npm run check` 的一部分，校验 `tokens.json` 与
  `frontend/src/app.css` 中的 `:root` 变量保持一致（双向：任一侧增删改都会失败）。

其中 `chrome`、`ops`、`accent`、`gray`、`status`、`statusBg`、`spacing`、
`borders`、`motion`、`shape`、`breakpoints`、`nodes`、`typography` 各块与 `frontend/src/app.css` 的
`:root` 分组同步；`desktop` 块存放桌面端专属值（系统字体栈、按下态颜色与主题覆写，Web 侧无对应物）。
`borders` 同时承载左侧状态轨道宽度（横幅、区块强调、导航标记）与深色壳细线，`controls` 承载控件高度阶梯，
`motion` 承载过渡时长与缓动。

`desktop.lightPalette` 与 `frontend/src/app.css` 的 `[data-theme='light']` chrome 覆写逐项一致，
保证两端浅色导航壳同为白底深字；`desktop.darkPalette` 与 `[data-theme='dark']` 的灰阶、状态色与节点色
逐项一致，保证两端暗色使用同一套反转阶梯。修改任一覆写时须同步另一端，避免主题解释再次分叉。

跨端刻意保留的形态差异：Web 采用直角与密集字阶，桌面采用 4px 圆角与原生可读字阶、系统字体栈；
两者仍共用 `shape` 与 `typography` 变量块，不引入各自硬编码的视觉常量。

`graph` 变量块存放关系域色与置信度衰减系数，Web 画布由 `graph-stylesheet.ts` 解析共享 CSS 变量，
桌面画布由 `design_tokens::Section::Graph` 的 `packed`/`factor` 读取同一份数据；新增关系域或调整置信度
表现时只改 `tokens.json` 与 `app.css`，避免两端域色或透明度漂移。

### 主题与可访问性策略

- 两端默认主题均为 `system`（跟随操作系统外观），按 `system → light → dark → system` 三档循环切换；
  Web 由 `displayStore` 监听 `prefers-color-scheme`，桌面由 `ThemeModeSetting::System` 跟随窗口外观。
  暗色画布同时依赖 `desktop.darkPalette` 与 `[data-theme='dark']` 中的 `graph` 覆写。
- Web 提供 skip-link、系统化 `aria-*`、`focus-visible` 与 `prefers-reduced-motion`；桌面复用 GPUI 原生
  焦点管理与 reduced-motion 偏好，并在侧栏折叠、状态栏操作、首页快捷入口与 Toast 关闭等控制上提供
  `accessibility_label`。侧栏宽度支持方向键微调（8px）与 `Home` 复位，与 Web 的拖拽手柄一致。
- Toast 队列两端容量同为 5 且均提供非颜色符号与关闭按钮标签；生命周期差异为刻意保留：Web 成功/信息 5 秒、
  警告/错误 10 秒自动消失，桌面仅成功/信息 5 秒自动消失，警告与错误保留至手动关闭，防止长操作结果被漏读。

## `glossary.json`

`glossary.json` 存放两端共有的核心业务术语中英对照与对应 i18n 键映射，覆盖状态、配置、检索、
监视等概念。`frontend/scripts/check-glossary.mjs` 校验 Web 与桌面端的中英文文案是否与术语表一致，
已纳入 `npm run check`（也可单独运行 `npm run check:glossary`）。新增跨端共用术语时须同步更新
术语表与四份 i18n 文件。

如需修改设计 token，请同时更新 `frontend/src/app.css` 与本文件，并运行：

```sh
cd frontend && npm run check:tokens
```

以及桌面端检查（清单路径，不经过根工作区）：

```sh
cargo test --manifest-path crates/app/cce-desktop/Cargo.toml
```
