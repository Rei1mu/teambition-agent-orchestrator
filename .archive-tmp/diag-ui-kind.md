# 诊断：tba sub "后台任务 vs 后台监听" 文案来源

范围：只读排查。未改源码、未装插件、未重启 DSH。
版本/安装：Desktop，DSH_INSTALL_DIR=D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh，
技能基目录 D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-agent-preset\skills\dsh-doc（dsh-doc skill）。

## 1. 工具输出 kind='background' 的来源

文件：D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js

- L155：output.schema.properties.kind = { type: "string", required: true, const: "background" }
  → 工具结果对象里 kind 被 schema 固定成 "background"。
- L190：execute 末尾 return { kind: "background", jobId, cwd: spec.workdir }
  → 返回值本身也硬编码 "background"，与 schema 一致。
- L162：render 文本 \`started background serve \${value.jobId} (tba sub)\`
  → 模型/用户在对话里直接看到 "background" 字样。
- L148：description "Start the background tba sub listener; ... Normal background jobs still use job_*."
  → 工具定义也把自己称作 background，并留下 "normal background jobs use job_*" 的歧义。
- L121-123 / L192：presentCall = presentJobCall("Start tba sub listener", "execute")
  → 卡片 kind 是 "execute"（UI 卡片呈现用），不是 job kind。
- L172-188：ctx.jobs.start({ kind: "serve", label: "tba sub", ... })
  → 真实 job kind 是 "serve"，label 是 "tba sub"。
- L42-52 / L209-214：publicJob 直接透传 job.kind；serve_list 因此显示 [serve]。
  job_list（@deepseek-ai/dsh-tool-jobs README.zh.md L33）同样按 job.kind 打印 \`<id> [<kind>] <status> — <label>\`。

结论：kind='background' 是 preset 自己在 serve_start 的 schema/返回值/render/description 里写死的展示文案；
真实注册表里的 kind 一直是 "serve"。二者不一致纯粹是 preset 的措辞问题，可以改成 "serve" 以对齐。

## 2. DSH UI 是否按 job.kind 渲染 "后台任务"

对 D:\dsh\resources\app.asar\dsh\node_modules 做 ASAR 感知的有界搜索（ELECTRON_RUN_AS_NODE=1），
搜索 kind === "serve" / kind==="serve" / 后台任务 / 后台监听 / background task / background listener：
**没有任何一处按 kind==='serve' 分支，也没有任何 'serve'→'后台监听' 的文案映射。**

- @deepseek-ai/dsh-client-ui-jobs/src/client/JobListAction.tsx L212、L230：
  \`<span className={css.kind}>{job.kind}</span>\` —— 类型徽标直接显示原始 kind 字符串（即 "serve"）。
  L212/L230 同时显示 job.label（即 "tba sub"）。没有种类到中文名的翻译表。
- 同包 src/client/locales.ts L8-L10：'count.idle.*': '{count} 个后台任务'，'list.aria': '后台任务'；
  L50-L52 英文为 '{count} background jobs' / 'Background jobs'。这是整个头部件的固定标题，与 kind 无关。
- 同包 README.zh.md L12、L30、L34-38：头部控件统一叫"后台任务列表"，行按状态分组，没有监听类别。
- @deepseek-ai/dsh-client-ui-chat/src/client/locale.ts L68：'message.trigger.job': '后台任务状态更新'；
  conversation-nodes/README.zh.md L85：完成通知标题按 source.kind 取，tool-jobs 来源即"后台任务"。
  → serve job 完成时唤醒会话的通知标题也是"后台任务状态更新"。
- @deepseek-ai/dsh-client-ui-conversation/src/client/locales.ts L172/L174/L264：
  'tool.title.listJobs': '查看后台任务'、'tool.title.killJob': '取消后台任务'、'detail.jobs.count': '{count} 个后台任务'。

判定：用户看到的"后台任务"不是 UI 按 job.kind 分支出来的，也不是 UI 过滤掉了 serve 种类；
DSH 根本没有"后台监听"这个 UI 概念，所有 ctx.jobs 任务统一进"后台任务"面板/通知。
"后台任务"印象来自 (a) 头部件与完成通知的固定文案，(b) 对话里 serve_start 输出/渲染的 "background" 字样。
把工具 schema const 改成 'serve' 只会改变 (b)，不会改变 (a)——(a) 属 DSH 通用文案，preset 改不了。

## 3. persona / AGENTS 文案是否仍可能诱导误用

- D:\dev\mcp\AGENTS.md L26：已明确"tba sub 常驻监听必须用 serve_start()……不许用 run_in_background 或普通 job_* 启动监听，
  也不许前台等待；别用 job_output 轮询 serve job"。这条足够清楚，无歧义。
- D:\dev\mcp\dsh-tba-preset\cordis.patch.yml L29（tba 模式 persona suffix）：
  'tba sub listener: use serve_start(); manage it with serve_list/serve_output/serve_kill.
   Normal background jobs still use job_*. Bridge wakes you.'
  L139（tbaptc 模式）同上，另加 'Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.'
- 风险点：suffix 只说"use serve_start()"，没有显式禁止 ps 的 run_in_background 或 job_*；
  尾句 "Normal background jobs still use job_*" 与 serve_start 输出 kind='background'（L155/L190）、
  description "Start the background tba sub listener... Normal background jobs still use job_*"（L148）
  连起来，模型容易把刚启动的 listener 归类成"normal background job"，下一轮改用 job_* 或
  tools.ps({run_in_background:true, command:'tba sub'}) 再挂一条。tbaptc 的 "batch ps/... calls in one program"
  进一步增加走 ps 的概率。
结论：AGENTS.md 没问题；persona suffix 和工具 description 仍留有误用空间，值得补一句硬禁止。

## 4. 最小修复建议（仅建议，未执行）

A. 对齐工具输出（D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js）：
   - L155 schema const: "background" → "serve"
   - L190 return kind: "background" → "serve"
   - L162 render: "started background serve ... (tba sub)" → "started serve job ... (tba sub listener)"
   - L148 description 改为不再自称 background，并显式写 "Do not use job_* or ps run_in_background for this listener"
   这样 serve_start 输出与 serve_list/job_list 的 kind='serve'、label='tba sub' 一致，消除模型/用户对种类的误判。
B. 强化 persona suffix（cordis.patch.yml L29、L139）：把 "Normal background jobs still use job_*"
   改成明确互斥句，例如 "Never start/manage the tba sub listener with job_* or ps run_in_background;
   only serve_start()/serve_list/serve_output/serve_kill. Other (non-listener) background work still uses job_*。"
C. UI 侧：无过滤 bug，不需改。若产品上真要显示"后台监听"字样，需要新增 DSH UI 插件/本地化覆盖，
   把 client-ui-jobs 的 '后台任务' 文案与 dsh-client-ui-chat 的 'message.trigger.job' 文案按 kind='serve' 特化；
   这超出 preset 的最小修复范围，不建议本次做。

REPORT=D:\dev\mcp\.archive-tmp\diag-ui-kind.md; claim=none; status=ok
