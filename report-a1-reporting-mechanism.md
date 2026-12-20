# a1: 查汇报机制 —— 为什么子代理汇报写文件，而不写进 lead task 的子任务备注

任务：查系统提示词和 AGENTS.md，说明原因并给依据与结论。无代码改动。

## 结论（先说）
这是有意的「三层分流」设计，不是遗漏：
- **简报/报告结论**进**子任务 note**（`tba sub --tag aN` 写、`ask --done --text` 覆盖写；bridge 从 `get report <task_id>` 读回注入；lead 也用 `get report` 查）。
- **完整证据**（改动函数清单、编译/测试末 3~5 行、diff）进**本地详情文件**，只把路径交给上游。
- **聊天里只发一行** `OK aN <path>`，正文一律不贴；lead 对用户也只 `tba lead report --text "<一句结论>"`，要细节给路径。
所以「写文件 + 给路径」和「写进子任务备注」不是二选一：短的进备注，长的进文件，聊天只留指针。没把长文直接塞进备注，是因为 note 是**与简报共用的单槽覆盖位**、会被反复注入计费，而且父代理拿不到完整会话正文。

## 依据

### 1. 系统提示词层
- DSH 系统提示词明确：`parent does not receive your full transcript, tool output, or reasoning`；若最后一步是 `send_message`，完成通知**省略 final answer**，只送那条消息。→ 正文放聊天会被丢/不达，必须放可寻址的持久载体（文件或 note）。
- `dsh-tba-preset/tba-delegation-rule.js:4,14-15`（常驻 systemPrompt section）：`Lead: user liaison, no execution; ... All reports/ask/final rep: tba lead report <content>` —— lead 的汇报/提问/最终回复统一走 `tba lead report`，不转贴子代理正文。

### 2. AGENTS.md 入口块（src/ops.rs:6401-6407 ENTRY_BODY，v0.2.87 已注入）
- `子代理详情写文件，最后一条消息只发 OK aN <path> 或 FAIL aN <path>，聊天不贴正文。lead 对用户只用 tba lead report --text "<一句结论>"，不转贴子代理正文，要细节给路径。全程只用 aN 和 task_id。`
- 同句前半：`派活只跑 tba sub <task_id> --tag aN`，stdout 只认 `DISPATCH aN <task_id>` 一行；简报由 bridge 注入，不复述、不读全文。

### 3. 简报/职责短协议生成器（src/ops.rs）
- `subagent_workflow_text:4371-4380` 短协议第 2 条：详情写文件，最后一条只发 `OK aN <path>`；第 3 条：`ask <task_id> --done --text "报告正文"` 写进任务备注（不是评论），lead 用 `get report` 查；第 7 条：编译/测试结果末 3~5 行 + 改动函数清单写进详情文件，不在聊天贴。
- `subagent_brief:4355-4361` 与函数注释 `4365-4368`：`长度有成本：每派一个子代理就重发一份，所以派活/提问/收尾这类主代理规则一律不在这里复述……简报只留一行指路`。重复内容按份数计费，是「短」的直接动因。
- `workflow_text_zh:5807-5808` 第 4 条：报告用 `ask --done --text` 写备注，lead 对用户只 `lead report --text "<一句结论>"`，**不转贴正文，要细节给路径**。

### 4. note 的读写机制（为什么长文不进备注）
- `Ctx::write_task_note:1038-1046`：**覆盖式**写入，`简报和交付报告共用同一条 note，后写覆盖前写——get report / lead report 读回的永远是最新一段，不会把派活简报和报告拼在一起重复计费`。注释还写明：一个 agent 一个任务，无并发覆盖；评论留给用户，wait 读评论只看到用户的话；备注在网页任务详情第一屏可见，结论不被评论淹没。→ note 定位是「单槽、最新一段、第一屏结论」，不是长文归档。
- `cmds.rs:392-409 write_subagent_brief`：`tba sub --agent-tag aN` 把完整简报**覆盖**写进 note，`bridge 改从 tba get report <task_id> 读这段正文注入子代理`。→ note 同时是简报的传输带；把大段报告写进去，等于让它随每次注入重复计费。
- `ops.rs:3139-3192 ask_with_report`：`--text` 报告整段覆盖 note（get report 读到纯报告正文），不带 `--text` 则保留原 note；问题正文走邮件 + 待回复字段，不写备注冲掉正文。→ 备注是给 `get report` 的短结论位，长证据若塞进去会顶掉简报/报告正文。
- `ops.rs:7258-7274 lead_report_reuses_active_lead_task`：`lead report 必须复用同会话 lead task，并把汇报留在该 task 备注里`，转「已解决」。→ lead 对用户的汇报同样进 note，且只一句。

### 5. 三通道职责对照
- 子任务 note：简报 → 短报告结论（`get report` 可读，网页首屏可见，随注入计费）。
- 本地详情文件：完整证据（编译/测试输出、函数清单、diff），按需打开，不进上下文、不计费。
- 聊天 `OK aN <path>`：仅完成回执与路径指针；父代理只看这行，正文靠文件/note 自取。

## 改动函数清单
无代码改动（本次为调研任务）。涉及阅读的函数/位置：`Ctx::write_task_note`、`subagent_workflow_text`、`subagent_brief`、`workflow_text_zh`、`ask_with_report`、`write_subagent_brief`、`lead_report`；常量 `ENTRY_BODY`；脚本 `dsh-tba-preset/tba-delegation-rule.js`。

## 验证（末 5 行）
- grep + 分段读比对：AGENTS.md 入口块 v0.2.87 与 ops.rs:6401-6407 ENTRY_BODY 逐字一致。
- grep 定位全部关键句，read 按行段核对（未整读大文件）。
- 本次无代码改动，未跑 cargo build/test。
- 结论可直接由上述源码注释与提示词原文支撑，无需运行验证。