# 后台监听独立栏显示报告（agent-7 / clm-18ea68edaa1e1438-0）

## 结论

按用户纠正拆成两栏：**普通后台任务栏完全交回 DSH 内置 `dsh-client-ui-jobs` 的 `id:'job-list'`（order 20）**，不再由 preset 以 `priority:-1` 覆盖；**后台监听另起独立 slot `tba-listener-list`（order 21，无 priority 覆盖）**，按钮只显示“x 个后台监听”，点击展开只含监听行的 portal 菜单。监听数据只来自 `GET /tba-serve/listeners`，普通 job 计数、路由注册、`ctx.jobs` 里没有监听这一事实均未改动。

## 依据

- 改前 `dsh-tba-preset/client.js:285-550`：`SplitJobListAction` 把 `serveRows` 与普通 `jobs` 合成一个 `rows`，单 trigger 文案为“{tasks} 个后台任务 · {listeners} 个后台监听”，单菜单分两段；slot 为 `id:'job-list', priority:-1`，等于覆盖了内置整个 JobListAction。
- 内置对照（从安装版 `D:\dsh\resources\app.asar` 提取 `dsh-client-ui-jobs/src/client/JobListAction.tsx` 与 `.module.css`）：`index.ts:37-51` 注册 `id:'job-list', order:20`，渲染器用 `count.idle.*`→“{count} 个后台任务”；trigger 为无边框透明底 28px、14px 图标 + 12px 计数、live 时图标带状态点；菜单 `createPortal(..., document.body)` + `position:fixed` + viewport fallback。恢复原样 = 不注册同名覆盖。
- `tba cap dsh-listener` 红线 1/2/6/7/8/9：监听不回 `ctx.jobs`、只用 HTTP 只读视图、菜单 portal 到 body、保留状态点与运行时长、用安装版真实 token。

## 改动

### dsh-tba-preset/client.js（唯一功能文件）

- 删除 `SplitJobListAction` 及 `id:'job-list', priority:-1` 覆盖；普通任务不再经过本插件任何计数/分组/菜单逻辑。
- 新增 `ServeListenerAction`（改自原组件，只保留监听相关部分）：
  - `rows = ordered(useServeRows().filter(isListener))`，不再读 `useJobs(s => s.rows[sessionId])`、不再合并普通 job；`listenerCount = groupCount(rows)` 用与原内置同口径的 live 优先计数；无监听时 `return null`。
  - `countText` 只有 `count.listeners.one/other` → "{count} 个后台监听"；trigger 与菜单里没有“后台任务”字样；菜单只有一个“后台监听”段，仍 `createPortal` 到 `document.body`，保留 `fixed` + viewport 兜底、状态点、运行时长、二次确认停止、输出/错误提示。
  - trigger 样式改为与内置 JobListAction 同构：`minHeight:28px`、无边框、透明底、tertiary 文字、14px 层叠图标 + 12px 计数、live 时图标右下状态点；紧凑断点隐藏文字，去掉旧 `1 · 1` 双计数文案。
  - `useServeRows()` 保留每秒轮询 `/tba-serve/listeners`、无变化不 setState、卸载清 timer；`OutputPanel` 不再对 serve 行调 `ctx.jobs.observe`。
- `apply`（改动函数）：仍注册 `tbaJobSplit` 字典与 inject face `hooks:{jobs:ctx.jobs.state}`（renderer 契约），但 slot 改为 `id:'tba-listener-list', order:21`（未设 `priority`）；`killJob(job)` 只对 `kind:'serve'` POST `/tba-serve/kill`，不再传 session 或回退 `ctx.jobs.kill`。

### src/preset_install.rs

- `embedded_tba_serve_plugin_is_present` 的源码断言：`TBA_CLIENT.contains("id: 'job-list'")` 改为 `contains("id: 'tba-listener-list'")`，并加 `!contains("id: 'job-list'")` 防回归；`hooks:{jobs:ctx.jobs.state}` 断言保留。

### 未改

- `dsh-tba-preset/tba-tool-serve.js`、`dsh-tba-bridge/index.js` 的 `/tba-serve/listeners`、`/tba-serve/kill` 注册实现（agent-5 在修 404）；`dsh-tba-preset/package.json` 版本已是 1.1.14（本次未重复改）；普通 job 计数与 `ctx.jobs` 的 watch/observe/kill 路径没有移到本插件。

## 验证（命令与最后几行）

1. `node --check dsh-tba-preset/client.js` → `NODE_SYNTAX_OK`（exit 0）。
2. factory stub（`.archive-tmp/client-listener-separate-check.cjs`，假 React hooks + 假 fetch + 2 个 serve 行 + 1 个普通 job）→
   `CLIENT_LISTENER_SEPARATE_OK {"id":"tba-listener-list","order":21,"texts":["2 个后台监听","后台监听"],"fetches":["/tba-serve/kill","/tba-serve/listeners"]}`。
   同时断言：无 `id:'job-list'` 覆盖、`spec.priority === undefined`、inject face 仍为 `hooks/killJob`、菜单 portal 到 body、普通 job label 不出现在监听树里、非 serve 行不走 HTTP kill。
3. MSVC 离线单测最后几行：
   ```
   running 236 tests
   ....................................................................................... 174/236
   ..........................................................
   test result: ok. 236 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.08s

   running 0 tests
   test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   ```
4. MSVC release 构建最后 3 行：
   ```
   warning: `tba-cli` (bin "tba") generated 1 warning
       Finished `release` profile [optimized] target(s) in 19.81s
   ```
   唯一 warning 是既存 `src/ui.rs:181` dead_code，与本次无关。

## 生效条件 / 未做

- DSH 需重载 `dsh-tba-preset` 或完全重启后刷新页面；当前运行实例仍加载旧 client，未做截图，不声称 live UI 已生效。
- `/tba-serve/listeners` 404 由 agent-5 另修；路由 404 期间监听栏会隐藏（无数据），修好后自动出现。
- 未部署 exe；`target/release/tba.exe` 已重新编译，是否覆盖由 lead / 用户决定。
