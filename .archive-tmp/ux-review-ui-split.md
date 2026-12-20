# DSH 顶部任务/监听拆分 UX 审查

claim=none

## 结论

不可交付（status=fail）。源码级发现 1 个阻塞、2 个高、3 个中、1 个低问题。无浏览器现场控制，未重启 DSH；`.archive-tmp/ui-before.png` 只是改前截图（仍显示“2 个后台任务”），不能作为改后视觉验证。

## 阻塞问题

### 1. 菜单未 portal，放在会被裁剪的 header actions 中

- 证据：`client.js:87-102` 的菜单是 `position: absolute` 且直接渲染在 trigger 同一个 root 内；`client.js:315-328` 把 root 放进 `conversation.session.header.actions`。
- DSH 已确认约束：`dsh-cordis-client-runner/src/client/slot-catalog.ts:2039` 明确写 “overflow is clipped and faded before the utilities, so overlays must portal”；`dsh-client-ui-conversation/src/client/contract/slots.ts:253` 同义；`ConversationRoot.module.css:84-101` 的 `.titleCluster` 实际是 `overflow: clip` 加遮罩渐隐。
- 内置对照：`dsh-client-ui-jobs/src/client/JobListAction.tsx:595-633` 用 `createPortal(..., document.body)`，配套样式 `JobListAction.module.css:83-109` 用 `position: fixed` 与 anchor fallback。
- 影响：用户点击计数后，菜单可能整块被 header 裁剪或淡出；主流程“看见计数 → 展开 → 区分两段 → 展开输出 → 停止”在第一步之后就不可靠。即使当前窗口下恰好能显示，也违反槽位契约。
- 建议：菜单改为 `createPortal(..., document.body)`，按内置写法用 fixed/anchor positioning，并保留 viewport fallback。

## 高优先级

### 2. 主题 token 名不存在，实际使用暗色字面 fallback

- 证据：`client.js:78-81, 96-99, 106, 111, 143, 151-165` 使用 `--dsw-alias-border-secondary`、`--dsw-alias-bg-secondary`、`--dsw-alias-text-secondary`、`--dsw-alias-bg-primary`、`--dsw-alias-text-primary`、`--dsw-alias-text-tertiary`、`--dsw-alias-border-tertiary`。
- 对安装的 DSH 全部 `@deepseek-ai` 源码搜索，这些 6 个自定义名命中 0 文件；实装 token 是 `--dsw-alias-label-tertiary`、`--dsw-alias-fill-l2`、`--dsw-alias-border-l1`、`--dsw-specific-menu` 等（`dsh-client-ui-theme/src/styles/design-platform.css:176-324`）。
- 影响：`var(...)` 永远取 fallback，而 fallback 是暗色硬编码（`#1f1f1f`、`#e6e6e6`、`rgba(255,255,255,0.12)` 等）。亮色主题下会出现深底浅字/错误边框，与内置 header action 不一致；`references/verification.md` 要求样式只用主题 token，字面色仅限 artwork。
- 建议：换成实装 token：文字 `label-primary/secondary/tertiary`、填充 `fill-l1/l2`、边框 `border-l1/l2`、菜单背景 `specific-menu`、圆角 `radius-sm`、阴影 `elevation-prominent`，不要暗色字面 fallback。

### 3. 组合计数没有紧凑态，窄窗口下 discoverability 下降

- 证据：`client.js:73-86, 195-201, 315-323` 始终显示完整文本；两组并存时文本变成“N 个后台任务 · M 个后台监听”，比内置单计数长得多。没有容器查询、没有 icon-only 回退。
- 内置对照：`JobListAction.module.css:39-81` 在 `@container (max-width: 460px)` 隐藏计数文字并显示 28px 图标按钮；header 本身 `headerActions` 是 `flex: none`（`ConversationRoot.module.css:171-176`），窄列直接进 `titleCluster` 的 clip 区域。
- 影响：在窄会话窗或子会话列，两个计数中最关键的信息可能先被裁掉；用户反而看不到“两个概念都存在”。
- 建议：为长文案提供 title/aria-label 完整文本、可见区缩短或 icon+两点状态；至少复用内置的 compact breakpoint 思路。

## 中优先级

### 4. 输出面板反馈明显降级

- 证据：自定义 `client.js:172-175` 只渲染 `<pre>{observedText(...)}</pre>`，不读 `observedView.gapBefore`、`observedView.error`。
- 内置对照：`JobListAction.tsx:290-309` 显示输出丢弃提示、流中断错误、TerminalBlock 的运行/完成/失败状态与复制。
- 影响：用户“展开输出”后，若输出流中断或较早日志被丢弃，界面没有任何提示；也无法复制输出。失败态只能从 row meta 猜。
- 建议：至少把 `gapBefore` 与 `error` 作为可见 notice 渲染，并保留状态/无输出文案；能复用 TerminalBlock 的 markup/CSS 行为更好。

### 5. 键盘与焦点行为弱于内置

- 证据：`client.js:203-217` 只在 Escape 关闭菜单；`client.js:315-328` 给菜单 `role="dialog"` 但不移入焦点、不回焦 trigger、没有 ArrowDown 打开。内置 `JobListAction.tsx:519-543, 580-585` 处理 Tab 桥接、Escape 回焦 trigger 和 ArrowDown 聚焦首项。
- 影响：键盘用户 Escape 关闭后焦点随菜单卸载丢失；`role=dialog` 没有对应焦点管理，读屏体验不一致。
- 建议：打开时把焦点交给菜单首个可操作项，关闭（Escape/外部点击/行消失）时回焦 trigger；补 ArrowDown；若无模态语义，考虑用 `role=menu/list` 而非 dialog。

### 6. 停止失败反馈不足

- 证据：`client.js:293-299` 失败时按钮文字是“重试停止”，但 `title/aria-label` 仍是 `kill.stop`（“停止 {label}”），没有内置 `kill.failed` 的“停止失败”提示（对照 `JobListAction.tsx:242-246`）。
- 影响：失败只通过短按钮文字表达，hover/读屏信息仍说“停止”，用户不知道刚才发生了失败。
- 建议：failed 状态的 title/aria-label 改为“停止失败，点此重试”，并保留 4 秒恢复。

## 低优先级

### 7. 语言覆盖少于内置

- `client.js:334-379` 只注册 zh/en；内置 `dsh-client-ui-jobs/src/client/index.ts:34` 注册 zh/en/ja/es/fr/de/ru/pt。其他语言会回退英文（`dsh-client-locale/README.md:34, 40`）。不影响中文主流程，但与内置 jobs 菜单不一致。

## 通过项（已审查）

- 语义分流正确：`client.js:13-17, 189-192` 把 `kind === "serve"` 及旧式 `tba sub` pwsh/bash 行归为监听，其余为任务；`taskCount/listenerCount` 分组计数，不把 serve 计入后台任务。
- 结构符合要求：单 trigger、单菜单；菜单顺序 `client.js:325-327` 是“后台监听 → 后台任务”，两组均用 `ctx.locale` 文案。
- 未 `require("@deepseek-ai/dsh-client-ui-primitives")` 或别的 Harness Client 包；只 `require("react")`（`client.js:4`）。`dsh.client.inject` 只做排序/授权（`package.json:18-23`）。
- 未读取别家 DOM/CSS 做定位；`document` 只用于本次弹层的 pointerdown/keydown 监听。
- 未重复注册内置 `job` namespace；使用独立 `tbaJobSplit`（`client.js:7, 334-379`）。
- 资源清理到位：`watchRows/observe` 的返回值由 effect 直接返回作 cleanup（`client.js:173, 186`），弹层监听器/计时器有清理（`client.js:203-242`），locale 注册在 `ctx.effect` 内（`client.js:334`），slot 注册由 `ctx.slots.inject` 管理（`client.js:380-391`）。
- 静态验证通过：`node --check dsh-tba-preset/client.js` exit 0；manifest 校验 name/version/exports/inject 均符合。

## 验证限制

- 未做浏览器现场控制；没有改后截图、控制台日志、light/dark 实测或 slot 运行态 inspect。上文关于裁剪/主题的判断来自安装版 DSH 源码契约与当前 bundle 源码对比，属于源码级结论。
- `.archive-tmp/ui-before.png` 仅证明改前顶部显示“2 个后台任务”，不能证明改后效果。

REPORT=D:\dev\mcp\.archive-tmp\ux-review-ui-split.md; claim=none; status=fail
