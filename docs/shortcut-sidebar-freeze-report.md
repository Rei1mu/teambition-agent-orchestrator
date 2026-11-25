# 排查报告：快捷代码自动展开侧边栏卡死，是否用户改的 preset 引起

claim=clm-18eac990dc901dcc-0  2026-11-24 05:24-05:32  纯只读，未改任何文件/配置/服务

## 明确结论
**不是你改的 dsh-tba-preset 引起的。** 快捷代码（快捷键/命令）展开侧边栏的完整触发链全部在 DSH 内置包 `@deepseek-ai/dsh-client-ui-sidebar-right` 里；dsh-tba-preset 在这条链上注册点为 **0**（全库 grep `sidebarRight|sidebar.right|openTab|openResource|toggleExpanded|shortcuts` 无命中）。preset 唯一 UI 注册是 `client.js:600` 的 `conversation.session.header.actions` slot（顶部「后台监听」按钮），与侧边栏展开不是一个 slot。

## 触发链（全部 DSH 内置源码，行号可查）
1. 命令注册：`dsh-client-ui-sidebar-right/src/client/index.ts:195-197` 在 apply 里调用 `registerSidebarShortcuts(ctx.shortcuts, controller, ...)`。
2. 快捷键定义：`.../shortcuts.ts:27-42` 注册 `sidebar.right.toggle`（别名 'right sidebar' / 'toggle right panel'）；桌面默认 `Ctrl/Cmd+Alt+B`（L30-32），web 为 `Ctrl/Cmd+Shift+B`（L33-34），生效区域 page/editable/terminal（L36）。resolve 命中后 L40 调 `sidebar.toggleExpanded()`。另 L43-63 的 `pane.split`（Ctrl+\）与 `pane.fullscreen.toggle`（Ctrl+Alt+Enter）、L65-96 的 `page.close/refresh` 也走同一 controller。
3. 状态变更：`.../service.ts:607-614 toggleExpanded()` → `host.openWithFocus(sessionId, ...)` → `actions.toggleExpanded(sessionId)`；store action 在 `.../stores.ts:337-339`（`planSetExpanded(state, !state.expanded)`）。
4. 若「快捷代码」是点击代码/文件/产物链接而自动展开：内置 `dsh-client-ui-chat/src/client/apply.ts:284-285`（链接打开方式设为 sidebar 时 `ctx.sidebarRight.openTab('browser',...)`）、`dsh-client-ui-deliverables/src/client/index.ts:80`（`ctx.sidebarRight.openResource(...)`）都会展开侧栏；最终到 `service.ts:661-681 openTabFromTarget()` → L667 `actions.setExpanded(sessionId,true)` / L672 `openTab()`。这些也全部是 DSH 内置调用，不经过 preset。
5. 布局重算：`dsh-client-ui-layout/src/client/AppFrame.tsx:143-168` 的 rAF-throttled ResizeObserver 测 frame 宽，L269-277 按 sidebar/cols 算栅格。依旧是 DSH 内置。

## 为什么不是 preset（逐项排除）
- preset 全库对 sidebar 相关 API 引用为 **0**（grep 结果为空）。preset 没有注册任何 `shortcuts.register` / `sidebar.right.toggle` / `sidebarRight` 服务调用。
- preset 的 `cordis.patch.yml` 里的 command 只有内置 `command-compact`（L84-85、L193-194），注释 L6 明确不挂 `command-goal`；没有任何 shortcut/侧栏命令。profile 的 `cordis.patch.yml` 里 `command:` 字段全是 MCP server 启动命令（mcp-tba/mortis/comfy，且 `disabled: true`），与侧栏无关。
- `dsh-tba-preset/tba-tool-serve.js:116` 的 `command: COMMAND` = 字符串 'tba sub'，是 shell 起常驻监听的进程命令，不是快捷代码/UI 命令。
- preset 唯一 UI slot：`dsh-tba-preset/client.js:600` → `conversation.session.header.actions`（顶部按钮），而侧栏展开按钮在内置 `header.corner`（sidebar-right index.ts:269-274）；两个 slot 不交叉。
- bridge（`C:/Users/user/tba/presets/dsh-tba-bridge/index.js`）只提供 HTTP wake/clear/serve 路由，没有 client 注册、没有 slot/shortcut。

## 卡顿可能机制（供排查，非定论）
若确实「展开后立即非常卡」，更可能是 DSH renderer 侧重渲染：展开时 `stores.ts:337-339` 改 state → seat 重挂 → `AppFrame.tsx:143-168` ResizeObserver 重排 → Chat/Workspace 大列表重绘（本会话已积累多轮长对话，截图有「展开其余 66 个会话」）。这是内置行为，preset 不参与。上一轮已验证 renderer PID Responding=True、/tba-serve/listeners 仅 105B、日志无栈；仍建议用户卡死时抓 DSH renderer 日志/截图确认是否窗口整体无响应。

## 改动
无（纯只读）。