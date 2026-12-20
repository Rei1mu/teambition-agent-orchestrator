# DSH 顶部任务/监听拆分修复报告

claim=clm-18ea4329195b4220-0

## 改动清单

1. 重写 \`dsh-tba-preset/client.js\`
   - 保持 \`window.__ModuleLoader__.load({ id: '@local/dsh-tba-preset', factory(require) {...} })\`；React 仅从 \`require('react')\` 取，使用 useState/useEffect/useRef/useMemo，不 import 任何 \`@deepseek-ai/dsh-client-*\`，不读别家 DOM/CSS。
   - factory 返回 \`{ inject: ['jobs','slots','locale'], apply(ctx) }\`。注册自己的 \`tbaJobSplit\` 命名空间（仅 zh/en），不再注册 \`job\`。
   - 用 \`ctx.slots.inject('conversation.session.header.actions', ...)\` 注册 \`id: 'job-list', order: 21\`，同 id 覆盖内置 JobListAction；注入 face 为 \`hooks: { jobs: ctx.jobs.state }\`、watchRows/observe/killJob（修正原 \`jobsState\` prop 和错误 id \`serve-list\`）。
   - 组件 props 按 renderer 契约读取 \`useJobs(s => s.rows[sessionId])\` 与 \`useJobs(s => s.observed)\`；挂载时 watchRows(sessionId)。
   - 分流：\`kind === 'serve'\` 或（pwsh/bash 且 label 含 \`tba sub\`）为后台监听，其余为后台任务。每组计数按 live(running/stopping)>0 优先，否则取该组全部行数；两组都空返回 null。trigger 文案：两组并存时 \`N 个后台任务 · M 个后台监听\`（英文对应），只有一组时只显示该组。
   - 单 trigger + 单 popover：点击开合、点击外部关闭、Escape 关闭；菜单内按“后台监听 / 后台任务”两段，行内显示 label、kind、status/detail，live 优先且 settled 按最新排序。
   - running 行两次点击停止：armed 3 秒确认、pending 禁用、failed 4 秒提示；observable 行展开后由 OutputPanel 的 useEffect 调 observe(sessionId, job.id)，卸载/折叠停止，输出读 \`observed[job.id]?.text\`。按钮均带 type、aria-expanded/aria-label、title；样式为内联 style + \`var(--dsw-*, fallback)\`。
2. \`dsh-tba-preset/package.json\`：版本 1.1.6 -> 1.1.7；\`dsh.client.inject\` 增加 \`@deepseek-ai/dsh-client-ui-jobs\`，保证内置先加载。
3. \`src/preset_install.rs\`：新增 \`TBA_CLIENT = include_str!("../dsh-tba-preset/client.js")\`；写 tba 预设 bundle 时同时写 \`client.js\`。更新内嵌源码断言与幂等写测试期望为 6 文件（含 client.js 与 tba-tool-serve.js）。
4. \`Cargo.toml\` / \`Cargo.lock\`：tba-cli 0.2.75 -> 0.2.76。
5. \`AGENTS.md\`：由 \`tba refresh\` 自动更新标记到 v0.2.76（未手改自动块）。

未新增 bundle、未用 plugin_manager、未改 profile 文件、未调用 serve_start、未重启 DSH、未跑 tba done/close/ask。

## 验证命令与输出摘要

- \`node --check dsh-tba-preset/client.js\` -> exit 0，无输出。
- Node factory 冒烟测试（stub window/require/ctx）-> id=\`@local/dsh-tba-preset\`；inject=[\`jobs\`, \`slots\`, \`locale\`]；locale=\`tbaJobSplit\`（zh,en）；slot=\`conversation.session.header.actions job-list 21 tbaJobSplit\`；inject face keys=\`hooks,watchRows,observe,killJob\`，hooks=[\`jobs\`]，killJob 返回 true。
- MSVC 环境 \`cargo +stable-x86_64-pc-windows-msvc test --offline\` -> \`test result: ok. 234 passed; 0 failed\`（含 \`preset_install::tests::embedded_tba_serve_plugin_is_present\` 与 \`bundle_write_is_idempotent_and_errors_are_visible\`）。
- MSVC 环境 \`cargo +stable-x86_64-pc-windows-msvc build --release --offline\` -> \`Finished release profile ... in 17.32s\`，exit 0；仅一条既有 warning：\`src/ui.rs:172 field 'paths' is never read\`。
- \`tba refresh\`（新 exe，不带 -f）-> \`已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）\`，AGENTS.md 第 1/52 行标记均为 v0.2.76。

## 部署与哈希

部署前只停止 \`CommandLine\` 严格等于 \`C:\Users\user\tba\tba.exe serve\` 的进程（首次 pid 26376；DSH 主进程又拉起同名 serve）。由于 \`tba.exe sub\` 进程也锁定同一映像，严格匹配的 serve 被停止后仍无法直接覆盖；将旧文件改名为 \`C:\Users\user\tba\tba.exe.old.20261123021321\` 后复制新 exe 到目标路径（未停止 sub 进程）。该备份文件因仍被运行中的进程占用，删除失败并保留。

SHA-256：

- \`D:\dev\mcp\target\release\tba.exe\`: \`f7b17ac8f0a5ee01a74c77e878996b5dab45dd0d317a7ba4405679d0dcdb5468\`
- \`C:\Users\user\tba\tba.exe\`: \`f7b17ac8f0a5ee01a74c77e878996b5dab45dd0dcdb5468\`
- \`D:\dev\mcp\target\release\tbagui.exe\`: \`4d1638b2330a373ea38ab8a86a76934f7e94b53efd51dfb813b9c9dd1ac7dc60\`
- \`C:\Users\user\tba\tbagui.exe\`: \`4d1638b2330a373ea38ab8a86a76934f7e94b53efd51dfb813b9c9dd1ac7dc60\`
- \`& 'C:\Users\user\tba\tba.exe' --version\` -> \`tba 0.2.76\`

## 还需用户操作

请重启 DSH 后刷新页面，再验证顶部会话头部的“N 个后台任务 · M 个后台监听”和菜单中的“后台监听 / 后台任务”两段。本次按授权未重启 DSH，也未做浏览器现场核验。

REPORT=D:\dev\mcp\.archive-tmp\fix-ui-split.md; claim=clm-18ea4329195b4220-0; status=ok