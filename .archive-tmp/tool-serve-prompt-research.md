# 调研：是否需要 tool:serve 提示词 section

claim=clm-18ea88744477c664-0，只读调研，未改代码/配置/profile。

## 结论（先说）

**当前不需要新增 `tool:serve` section。** DSH 内置没有、从未有过 `tool:serve` section，也没有 `TOOL_SERVE` 放置位；serve 指引已经分散在三处且已够用：`serve_start` 工具描述、tba/tbaptc persona suffix、以及 agent-3 正在改的 `tool:jobs` 文案（排除 serve_*）。再注册一条新 section 会重复同一事实，增加每轮 token。

若用户仍要求“像 tool:jobs 一样显式有一条”，建议新增一条**短** section，名字 `tool:serve`，放 **tba/tbaptc preset scope**（不要放全局 bundle，chat 模式没有 serve 工具）。不要 shadow，不需要覆盖同名 section。

## 证据

### 1. 内置 DSH 没有 tool:serve，也没有 TOOL_SERVE order

- 用 DSH 自带 Electron runtime（`ELECTRON_RUN_AS_NODE=1` + ASAR 感知 fs）有界扫描 `%DSH_INSTALL_DIR%/..\@deepseek-ai`（6125 个 js/ts/md/yml 文件）与 profile `C:\Users\user\.dsh\profiles\desktop`：
  - `systemPrompt.section(...)` 81 处，section 名包括 `tool:jobs`、`tool:bash`、`tool:pwsh`、`tool:read/write/edit`、`tool:glob/grep`、`tool:goal`、`tool:schedule`、`tool:subagent`、`tool:web_search/fetch`、`deployment:persona-prefix/suffix` 等；**没有 `tool:serve`**。
  - 同时搜 `tool:serve`、`serve_*` 在提示词注册上下文中的出现：**0 命中**。
- `@deepseek-ai/dsh-tool-jobs/src/index.ts:316-320`：唯一注册 `name: 'tool:jobs'`，`order: getSectionOrder('TOOL_JOBS')`，原文即 “Track every background job id you start. … Before giving a final answer, collect every still-relevant job with job_output …”。
- `@deepseek-ai/dsh-system-prompt/src/index.ts:133-169` 的 `SECTION_ORDERS` 表：`TOOL_JOBS: 1600`（148 行）、`TOOL_PTY: 1700`（149 行）、`DEPLOYMENT_PERSONA_SUFFIX: 10200`（168 行）。**表中没有 TOOL_SERVE**，所以在插件里写 `getSectionOrder('TOOL_SERVE')` 会抛错。
- `dsh/docs/subsystems/system-prompt.md:126-129`：section 按 name 精确匹配；scoped section 可 shadow global 同名；同层 duplicate 抛错。这条对新增 section 的约束见下。

### 2. dsh-tba-preset / profile 里也没有 serve section

- `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml`：
  - tba preset：persona suffix 在 29 行；`tool-jobs` 61 行、`jobs-prompt-fix` 64 行、`tba-tool-serve` 66 行。
  - tbaptc preset：persona suffix 在 142 行；`tool-jobs` 170 行、`jobs-prompt-fix` 173 行、`tba-tool-serve` 175 行。
  - 35-38 行注释明确记录“不要用 shadow 插件覆盖 tool:jobs”的两次失败史。
- `dsh-tba-preset\tba-tool-serve.js`：注册的是四个工具 `serve_start/serve_list/serve_output/serve_kill`（`serve_start` 在 174-175 行），**没有 `ctx.systemPrompt.section`**。文件头 `inject = ["tools","shell","workingDirectory","sandboxPolicy"]`（16 行），也没有 `systemPrompt`。
- `dsh-tba-preset\jobs-prompt-fix.js`：不注册 section，走 `system-prompt/assemble` waterfall 改写 `tool:jobs` 那句为 “…collect valid job_output only for regular job_* tasks; exclude serve_* …”。
- `dsh-chat-preset\cordis.patch.yml`：只有 `tool-jobs`（42 行），**没有 tba-tool-serve、没有 serve 相关提示词**。chat 模式本来就不该看到它。
- profile 侧 `C:\Users\user\.dsh\profiles\desktop` 只有 `dsh-win-pwsh7` 注册 `systemPrompt.section`；无 serve section。

### 3. serve 指引现在实际在哪

1. 工具描述：`tba-tool-serve.js:175` — “Start (or reuse) the tba sub listener; manage it with serve_list/serve_output/serve_kill. Do not start or manage this listener with job_* or ps run_in_background; use serve_start/serve_list/serve_output/serve_kill.”
2. persona suffix（`cordis.patch.yml:29,142`，order 10200）— “tba sub listener: use serve_start(); manage it with serve_list/serve_output/serve_kill. Never start or manage the tba sub listener with job_* or ps run_in_background; only serve_start()/serve_list/serve_output/serve_kill. Other non-listener background work still uses job_*. Bridge wakes you.”
3. `tool:jobs` section：agent-3 的 `jobs-prompt-fix.js` 把通用收集句改成排除 serve_*。注意：本次会话的工具:jobs 仍是**原文**（未排除 serve_*），说明源码改动对已运行会话不生效，必须新会话/重启 DSH 才能验证。

## 要不要加：判断与建议

不需要。理由：
- tool:jobs 的收集规则已被改写为排除 serve_*，补上“别用 job_output 收尾 serve”这个缺口；
- serve_start 的描述和 persona suffix 已说清“只能用 serve_* 管监听”；
- DSH 的 tool 提示词 section 是“一个工具/一组工具一段说明”的机制，新增一条只会在每轮重复同一事实（tool-design 文档也要求 “Say each fact once”）。

如果决定加（用户明确要“对称”），最小方案：
- **名字**：`tool:serve`（内置无同名，profile 无同名，不会撞名，也不需要 shadow）。
- **放置**：在 `@local/dsh-tba-preset` 内新增/复用插件，挂到 preset-tba 和 preset-tbaptc 的 plugins 里（与 `tba-tool-serve` 同一个插件即可），**不要进 profile bundles**。理由：chat preset 没挂 serve 工具，全局注册会白白占 token 且误导。
- **order**：不能用 `getSectionOrder('TOOL_SERVE')`（表里没有）；用字面量 `1650`（TOOL_JOBS 1600 与 TOOL_PTY 1700 之间）即可。若想“最后看到”，可用 >10200 的数字，但那会和 persona suffix 语义重叠，不推荐。
- **plugin 写法**：若复用 `tba-tool-serve.js` 注册 section，必须把 `"systemPrompt"` 加进 `inject`，否则 Cordis 代理读 `ctx.systemPrompt` 会抛 `cannot get property "systemPrompt" without inject`；注册要包在 `ctx.effect` 里返回 disposer。同一 scope 只能有一个插件注册 `tool:serve`。
- **建议文案（短版，只讲增量）**：
  ```
  tba sub listener: serve_* tools (serve_start/serve_list/serve_output/serve_kill) manage a long-lived listener, not a disposable job. Do not collect it with job_output or stop it with job_kill; the bridge wakes you. Regular background work still uses job_*.
  ```
  注意不要把 persona suffix 和 serve_start 描述里的句子原样再抄一遍。

## 未验证 / 需 lead 决策

- 未重启 DSH、未新开会话，所以 agent-3 的 `jobs-prompt-fix.js` 是否已在 live 会话生效，本会话无法确认；只在源码层确认已挂载（`cordis.patch.yml:64,173`）。
- “是否要为了对称性加 section”是产品口味问题；技术上不必须。若要加，建议派一个改动任务（改 preset + 版本 bump + 重启验证），不要由本次只读调研顺手改。
