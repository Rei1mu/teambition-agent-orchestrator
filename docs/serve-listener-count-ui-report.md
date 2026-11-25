# 顶部后台监听计数适配新 registry 报告（agent-3 / clm-18ea81716b76986c-0）

## 结论

方案 B 后 `tba sub` 监听只存在于 `tba-tool-serve.js` 的插件级 registry，`ctx.jobs` 里再没有 `kind:'serve'` 行；`client.js` 原来的 `rows.filter(isListener)` 因此筛不到，顶部只剩任务计数。本次把**监听数据源换成同一 registry 的只读 HTTP 视图**，Web 顶部恢复「n 个后台任务 · n 个后台监听」的原有合并计数/分组/菜单/点击/展开样式；普通后台任务计数与 `serve_*` 工具行为均不变。

## 调研依据

- `dsh-tba-preset/client.js:14-18,295-323,624-646`（改前）：`isListener` 只按 `job.kind === 'serve'` 或 label 匹配；`rows = ordered(jobs)` 来自 `ctx.jobs.state.rows[sessionId]`；`countText` 用同一 locale key 把任务与监听计数拼成一段；slot 仍是 `id:'job-list', priority:-1, hooks:{jobs:ctx.jobs.state}`。
- `dsh-tba-preset/tba-tool-serve.js:4-8,61-70,216-234`（改前）：文件头明确写了方案 B 不注册 `ctx.jobs`；`listeners: Map` 是唯一 registry；`serve_list.execute` 返回 `[...listeners.values()].map(publicJob)`。
- DSH 安装版（0.2.2-rc.5）源码：`dsh-host-webserver/src/index.ts:51-58` 支持 `ctx.webServer.register({kind:'exact', path, handler})`；`dsh-api-gateway/README.md` 说明自定义 Typert Remote 需要构建期生成 contribution，不是最小改法；`dsh-client-connection/src/client/rpc.ts` 的通用 RPC 只走已装配的 API namespace。现有 profile bridge 也用 `ctx.webServer?.register`（`C:/Users/user/tba/presets/dsh-tba-bridge/index.js:446-454`），所以“host 暴露 exact 路由 → browser fetch”是最小且同构的桥。
- `tba cap dsh-listener` 红线 1/6/7/11：不改 `serve_*` 工具语义、不把监听塞回 `ctx.jobs`、保留 `priority:-1` 与 `hooks.jobs`、文件清单仍由 `preset_install.rs` 覆盖（本次未新增文件）。

## 改动

### dsh-tba-preset/tba-tool-serve.js
- 新增常量 `SERVE_LIST_PATH = '/tba-serve/listeners'`、`SERVE_KILL_PATH = '/tba-serve/kill'`，均只读同一个 `listeners` Map。
- 新增 `requestStop(id, reason)`、`sendJson`、`serveListRoute`、`serveKillRoute`；`apply` 在既有 `ctx.effect` 内注册两条 exact 路由并在卸载时 dispose，注册失败时可选链静默（headless 无 webServer 不影响工具）。
- `serve_kill.execute` 改为调用 `requestStop`，返回对象与原先逐字一致；`serve_start/list/output` 未动。
- GET `/tba-serve/listeners` 返回与 `serve_list` 相同的 `publicJob` 数组；POST `/tba-serve/kill` 只接受 `{job_id, reason?}`，复用同一 stop 逻辑，供顶部菜单原有的停止按钮使用。

### dsh-tba-preset/client.js
- 新增 `useServeRows()`：每秒 fetch 一次 `/tba-serve/listeners`，JSON 无变化则不 setState，卸载时清 timer；失败静默并继续轮询。
- `SplitJobListAction`（改动函数）：`serveRows` 与新 `jobRows` 合并成 `rows` 后交给原有 `ordered/isListener/listeners/tasks/groupCount/countText/compactText/section/renderRow`；serve 行去重且 `kind:'serve'` 仍被 `tasks` 排除，所以任务计数不受影响。`hasRows/hasLiveRow` 现在也把监听算进去，只有监听时顶部不再消失。
- `OutputPanel`（改动函数）：serve 行跳过 `ctx.jobs.observe`（新 registry 的 id 不在 job registry，避免无谓错误流），其余渲染、展开、locale 文案完全不动。
- `apply`（改动函数）：`inject.killJob` 对 `kind:'serve'` 行 POST `/tba-serve/kill`，普通任务仍走 `ctx.jobs.kill`；`pressKill` 改传整个 job 对象。
- 未改：`id:'job-list'`、`priority:-1`、`hooks:{jobs:ctx.jobs.state}`、`count.*`/`section.*` locale、`countText` 拼接顺序、`createPortal` 菜单与 viewport 兜底。

### dsh-tba-preset/package.json
- version `1.1.12` → `1.1.13`，让 GUI 一键安装的版本门重新写盘（嵌入副本需重新 build/release 才会带上）。

## 验证（最后 3~5 行）

1. `node --check dsh-tba-preset/client.js` 与 `node --check dsh-tba-preset/tba-tool-serve.js` 均 exit 0。
2. `node tests/serve-decoupled.test.mjs` → `SERVE_DECOUPLED_OK calls=2 sandbox=2`（exit 0）。
3. `node tests/bridge-dispatch.test.mjs` → `bridge dispatch tests passed`（exit 0）。
4. 临时 factory stub（假 React hooks + 假 fetch + 1 个普通 job + 1 个 serve registry 行）渲染 `SplitJobListAction`：`CLIENT_LISTENER_COUNT_OK ["1 个后台任务 · 1 个后台监听","1 · 1"]`，并断言 slot 仍为 `priority=-1`、`hooks.jobs` 仍是 state 函数。
5. 临时 Host stub（假 `ctx.webServer.register`）：`SERVE_HTTP_ROUTES_OK`；断言两条路由路径、GET 返回 `publicJob`、POST kill 的 outcome 与进程被杀、卸载时 dispose 路由。
6. MSVC 离线测试最后两行：
   ```
   test result: ok. 236 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s
   test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   ```
7. MSVC release 构建最后两行：
   ```
   warning: `tba-cli` (bin "tba") generated 1 warning
       Finished `release` profile [optimized] target(s) in 15.70s
   ```
   唯一 warning 是既存 dead_code，与本次改动无关。

## 生效条件 / 未做

- DSH 主进程仍加载旧插件：需重载 `dsh-tba-preset` 或重启 DSH，并刷新 Web GUI（当前 `pnpm run dev:web` watcher 未核实，不声称 HMR 已生效）。
- 未部署 `tba.exe`；`target/release/tba.exe` 已重新编译但没覆盖 `C:/Users/user/tba/tba.exe`，因此 GUI 一键安装副本仍是旧内嵌版本。
- 没有新增 preset 文件，`preset_install.rs` 的 7 文件清单与断言不变；未改 bridge、未改 `serve_*` 工具 schema/输出、未改普通 job 计数逻辑。
