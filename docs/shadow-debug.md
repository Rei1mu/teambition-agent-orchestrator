# DSH 插件 shadow 规则未生效排查

结论：那条提示词不是被“shadow 掉后失效”，而是**根本没有生效的 shadow 配置**。它来自 DSH 内置 `@deepseek-ai/dsh-tool-jobs`，以 systemPrompt section `tool:jobs` 注册；当前 preset 仍挂载 `tool-jobs`，且没有任何同名 shadow 插件注册。所以 lead agent 的上下文里仍有原文，并多调了一次 `serve_output(wait:true)`。

## 1. 规则来源

内置插件源码：

- `D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-tool-jobs\src\index.ts:316-320`

```ts
ctx.systemPrompt.section({
  name: 'tool:jobs',
  order: ctx.systemPrompt.getSectionOrder('TOOL_JOBS'),
  text: 'Track every background job id you start. ... Before giving a final answer, collect every still-relevant job with job_output (set wait: true only when you are genuinely blocked on it), and job_kill jobs that stopped mattering.'
})
```

同一段文本在 `README.md:132` 也有记录。全盘搜索只在 dsh-tool-jobs 的 README/README.zh/lib/src 命中，本地 profile/preset 里没有通过配置注册这段文本。

## 2. 当前会话实际加载

- 会话 ID：`25b0371f-50fd-4650-b35e-8725916dad9c`
- 投影缓存：`C:\Users\user\.dsh\storages\session_projcache\sessions\25b0371f-50fd-4650-b35e-8725916dad9c.json`
- 读出 `agentPreset="tbaptc"`，`workingDirectory="D:\dev\mcp"`，`contextHeaders.headers[0].tools=["run_code"]`。
- profile `cordis.patch.yml:35-39`：`agent-preset-registry.selectedDefault: tbaptc`。
- profile `package.json:23-36`：启用 bundle `@local/dsh-tba-preset`，链接到 `D:\dev\mcp\dsh-tba-preset`（两边 package.json 都是 v1.1.14）。

`preset-tbaptc` 的插件清单（`D:\dev\mcp\dsh-tba-preset\cordis.patch.yml:134-168`）：

- `persona`：suffix 在 139 行，含 tba sub listener 例外：“Never start or manage the tba sub listener with job_* or ps run_in_background...”
- `identity-shadow`：140-141 行，只 shadow `harness:identity`（`identity-shadow.js:13-17`）
- `tba-delegation-rule`：143-144 行
- `tool-jobs`：167-168 行，**仍挂载**
- 没有 `jobs-shadow` / `tool:jobs` shadow 插件行。

## 3. shadow 机制与失败原因

DSH 文档 `D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh\docs\subsystems\system-prompt.md:126-129`：

> Register an ordered prompt section in the calling context's scope. A scoped section shadows a global section with the same name; duplicates within one layer and non-finite orders throw.

所以 shadow 是按 section **name** 精确匹配、且要求 shadow 位于子 scope；不是按文本片段匹配。

`identity-shadow.js:5-7` 能生效，是因为它在 preset scope 注册同名 `harness:identity`，覆盖 global 的同名 section。

`tool:jobs` 的情况不同。`dsh-tba-preset\cordis.patch.yml:35-38` 已记录失败史：

1. 用绝对路径引用 shadow 插件时，loader 当作 bare specifier 解析，插件 `never started`。
2. 改包名后，如果把 shadow 和 `tool-jobs` 同时挂在同一个 preset scope，两个插件注册同名 `tool:jobs` section，属于同一层 duplicate，会抛错；不会形成“子 scope shadow global”。
3. 因此最终方案是放弃 shadow，把 tba sub 例外写进 persona suffix（order 约 10200，排在 tool-jobs 之后，模型最后看到）。

## 4. 为什么会多一次 `serve_output(wait:true)`

persona suffix 只说“Never start or manage the tba sub listener with job_* or ps run_in_background”，没有取消内置 `tool:jobs` 的通用要求：“Before giving a final answer, collect every still-relevant job with job_output (set wait: true only when you are genuinely blocked on it)”。

lead agent 看到的是内置 `tool:jobs` 原文，加上 persona suffix 的例外，两者冲突但未覆盖通用规则；于是按通用规则对 serve 监听也做了 `job_output(wait:true)`。

## 5. 验证记录（无代码/配置改动）

- 搜索 `Track every background job|still-relevant job|genuinely blocked`：本地 `D:\dev\mcp`、profile、`C:\Users\user\tba\presets` 均 0 命中；只在 DSH 内置 dsh-tool-jobs 的 4 个文件命中。
- 搜索 `tool:jobs|jobs-shadow|shadow-jobs|jobs.*shadow`：只在 `dsh-tba-preset\cordis.patch.yml:35,37` 命中“不要用 shadow 插件覆盖 tool:jobs”和同 scope 撞名说明。
- `git log --all --name-status -- '*shadow*'`：仓库历史只有 `identity-shadow.js`，没有 jobs/tool:jobs shadow 插件。
- 未跑编译/测试：本任务是只读调研，没有改代码或配置。

建议修复方向（未执行）：若要彻底去掉这段通用规则，应在**不同于 tool-jobs 的子 scope**注册同名 `tool:jobs` 空 section，或从 preset 中移除 `tool-jobs` 并自行提供所需 job 工具；不要在同一 preset scope 里同时挂 `tool-jobs` 和同名 shadow 插件。短期可把 persona suffix 改成明确写“serve 监听是长期后台监听，不用 job_output/job_kill 收尾”，但那只是后置例外，不是 shadow。
