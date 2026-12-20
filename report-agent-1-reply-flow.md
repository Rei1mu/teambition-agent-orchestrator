# subagent 回复流程的依据规则（只读调研）

- claim_id: clm-18eaae4ba838377c-0
- 范围: 系统提示词 RULE / AGENTS.md / tba sub 生成的 dispatch brief；未改源码、未编译、未提交。

## 一、规则来源逐条原文

### 1. 系统提示词：tba-delegation-rule.js 的 RULE

文件：`D:\dev\mcp\dsh-tba-preset\tba-delegation-rule.js`。该文件当前是 untracked（`git status --short` 显示 `?? dsh-tba-preset/tba-delegation-rule.js`），所以 `git diff` 无输出；旧版原文取自本会话首次 read（2026-11-23 10:20）的第 16 行。

- 注入方式（当前文件 13-14 行）：`export const name = "tba-delegation-rule"` / `export const inject = ["systemPrompt"]`；19-24 行 `ctx.systemPrompt.section({ name: "tba:delegation-rule", order: 10250, text: RULE })`。
- 生效时机（当前文件 9-10 行原文）："Takes effect in NEW sessions after the bundle is installed/updated; existing sessions need a reload."
- **本会话实际生效的是旧版 RULE**（编辑前第 16 行）：
  "To delegate, first tba create/claim a task to get claim_id, then run tba sub <claim_id> --agent-tag agent-N and pass the generated DISPATCH receipt to the child; no claim means no delegation. Lead: dispatch only; never paste child output. Child: details to file; last call send_message('lead','<path>;<claim>;<status>'), then end."
- **源码已改成新版（当前文件第 17 行）**：
  "To delegate, first tba create/claim a task to get claim_id, then run tba sub <claim_id> --agent-tag agent-N and pass the generated DISPATCH receipt to the child. Lead: user comms and dispatch only; never do the work yourself. Child: details to file; last call send_message('lead','<path>;<claim>;<status>'), then end."
- 顶部注释注释版（当前文件 3-7 行）：`Resident system rule (English, short):` 下为同一段最终文本的可读换行版，第 6 行 `Lead: user comms and dispatch only; never do the work yourself.`，第 7 行 `Child: details to file; last call send_message('lead','<path>;<claim>;<status>'), then end.`。
- 两版差异：删 `no claim means no delegation`；Lead 从 `dispatch only; never paste child output.` 改成 `user comms and dispatch only; never do the work yourself.`。**Child 的最后一步 send_message 回执句两版完全相同**，所以本会话即使还是旧版，回执动作不受影响。
- 为什么当前会话还是旧版：本会话在第一次任务（改这个文件）之前已经启动，文件第 9-10 行明确 existing sessions need a reload；本会话未做 DSH 重启/reload。新会话或 reload 后才读到新版。

### 2. AGENTS.md（工作区规则，D:\dev\mcp\AGENTS.md）

- 第 6 行原文：`**lead** 不自己写，优先派子代理干活：动手活（改代码/查文件/编译/验证/调研）整包派给子代理，只保留整合、收尾、拍板、ask。首次派子代理前先给自己 `tba lead start "<≤20字主题>"`（每会话一条，绑本会话）；同一工作区只留一条活动 lead，汇报和提问统一用 `tba lead report "<内容>"`，子任务阶段性和最终汇报都走它。**给lead:回 1 = 同会话task整批转已完成，tba会自动转**（保留 `lead_finalize_peers`：同会话子任务统一 close），lead禁自己 done/close。`
- 第 7 行原文：`**子代理**：先 tba 建/领任务拿 claim_id，再 `tba sub <claim_id> --agent-tag agent-N`；无 claim 不许派；这条命令会自动 ensure 当前工作区唯一 lead。派活/子代理分配（复用/新开/agent-N）由主代理自行决定，不问用户；只有业务方案、不可逆操作、需求歧义才 ask。`
- 第 8 行原文：`**tba ask**：普通 `ask -q`=待回复；`ask --done`=已解决；用户回 1=已完成，回 2=tba memory 写进tba的项目记忆,回3+=agent提供的其他选项。`
- 第 9 行「交回与回复」原文：`**交回与回复**：做完跑 `tba note <claim_id> --text "改了什么/怎么验"` + `tba ask <claim_id> --done`；拍板用 `tba ask <claim_id> -q "问题"`（无 claim 用 `tba ask -q`，自动新建一条 task 并转待回复），选项纯文本、从 3 起（1/2 保留）。主代理要用户拍板也走 CLI ask 发邮件，不直接在聊天框给选项。提问汇报只用 CLI `tba ask`（发邮件+Teambition）；别用 ask_user_question 弹窗，也别用 MCP ask_user（唤醒旧会话）。会话窗直接回也行：先 `tba reply <claim_id>` 推回进行中再干活。只有用户能 done/close。`
- 第 10 行原文：`**收到用户回复自己判断分派**：发出 `tba sub` 进监听后收到回复，先 `tba reply <claim_id>` + `tba events --claim <claim_id>` 读回原话，再判断继续当前子代理（send_message 续活）还是新任务派新子代理。`
- 第 11 行「Lead 瘦身」原文：`**Lead 瘦身**：派完子代理只留 DISPATCH 回执，不重贴简报；子代理详情写报告文件，最后一步 `send_message({agent:"lead", message:"REPORT=<path>; claim={id}; status=<ok|fail>"})` 后直接结束，不再调工具；lead 只读短回执，不用 `tba events --full`。`

### 3. tba sub <target> 生成的 dispatch brief（任务级指令）

- 模板来源：`D:\dev\mcp\src\ops.rs:3820-3843` `subagent_workflow_text()`；由 `subagent_brief()` 写进 dispatch JSON 的 `brief` 字段（`src/cmds.rs:373-391` `write_dispatch`）。
- 本任务实际 dispatch：`C:\Users\user\tba\data\dispatch\agent-1-clm-18eaae4ba838377c-0.json:1`（单行 JSON，read 工具会截断长行，此处按 JSON 字段提取）。末尾交回段原文：
  `## 交回主代理`
  `详细结果写报告文件；最后一个工具调用必须是 `send_message({agent:"lead", message:"REPORT=<path>; claim=clm-18eaae4ba838377c-0; status=<ok|fail>"})`，随后立即结束，不再调用任何工具，final answer 不写详细结果。主代理用 claim_id（clm-18eaae4ba838377c-0）收尾并视情况提问。`
- 对应模板原文 `src/ops.rs:3839-3840`：`## 交回主代理` / `详细结果写报告文件；最后一个工具调用必须是 `send_message({{agent:"lead", message:"REPORT=<path>; claim={id}; status=<ok|fail>"}})`，随后立即结束，不再调用任何工具，final answer 不写详细结果。主代理用 claim_id（{id}）收尾并视情况提问。`
- 职责段模板原文：
  - `src/ops.rs:3824`：`2. 干完把「改了什么/怎么验」写进任务备注（不是评论）：`{exe} note {id} --text "改了什么/怎么验"`。...`
  - `src/ops.rs:3825`：`3. 问用户：... 交回确认 `{exe} ask {id} --done`（发邮件+转已解决；用户回 1 才升级已完成）；回复先 `{exe} reply {id}` 再 `{exe} events --claim {id}` 读原话。`
  - `src/ops.rs:3827`：`4. **不要自己 done / close**：用户回 1 后由 tba serve 聚合器自动 finish。这是本简报里唯一一条 done/close 规则。`
- DSH 机制注释 `src/ops.rs:7967`：`// DSH 只在最后一条工具调用是 send_message 时才省略子代理 final answer；简报必须要求短回执。`（测试 7969-7978 断言短回执模板与 "final answer 不写详细结果"）。

## 二、结论：subagent 做完后的实际回复动作序列

不是二选一，而是三处叠加：系统 RULE（旧版仍生效）管最后回执，AGENTS.md 管 note/ask 与 lead 侧，dispatch brief 把 AGENTS.md 的职责与交回段随任务下发给子代理。

1. 写报告文件（详情不进 final answer）——依据 AGENTS.md:11 `子代理详情写报告文件` + dispatch brief `## 交回主代理` / `src/ops.rs:3840`。
2. `tba note <claim_id> --text "改了什么/怎么验"`——依据 AGENTS.md:9 `做完跑 ...` + brief 第 2 条 `src/ops.rs:3824`（本任务 dispatch 同文）。
3. `tba ask <claim_id> --done`——依据 AGENTS.md:9 同句 + brief 第 3 条 `src/ops.rs:3825`；状态语义见 AGENTS.md:8。禁止自己 done/close：AGENTS.md:9 `只有用户能 done/close` + brief 第 4 条 `src/ops.rs:3827`。
4. 最后一个工具调用 `send_message({agent:"lead", message:"REPORT=<path>; claim=<claim_id>; status=<ok|fail>"})`——依据系统 RULE 的 Child 句（旧版第 16 行 / 新版第 17 行，文字相同）、AGENTS.md:11 的同款模板、brief `src/ops.rs:3840`。之后不再调用任何工具，final answer 不写详细结果（只留极简确认），依据是 brief `随后立即结束，不再调用任何工具，final answer 不写详细结果` 与 `src/ops.rs:7967` 的 DSH 省略 final answer 条件。

lead 收到后做什么：
- 只读短回执，不重贴简报、不用 `tba events --full`——AGENTS.md:11 `lead 只读短回执，不用 tba events --full`。
- 汇报与提问统一走 `tba lead report "<内容>"`，子任务阶段性和最终汇报都走它——AGENTS.md:6。
- 收到用户回复要判断分派时，先 `tba reply <claim_id>` + `tba events --claim <claim_id>` 读原话，再决定续活或新派——AGENTS.md:10。
- lead 禁自己 done/close（AGENTS.md:6 `lead禁自己 done/close`），收尾由用户回 1 后 tba 自动转。

## 三、当前会话实际生效 vs 源码已改需重启

- 当前会话（本 DSH 会话）实际生效：旧版 RULE，仍含 `no claim means no delegation` 与 `Lead: dispatch only; never paste child output.`；Child 回执句与新版一致。原因：文件第 9-10 行注明 existing sessions need a reload，本会话在首次任务改文件前已启动且未重启。
- 源码已改：`tba-delegation-rule.js:17` 已是 `Lead: user comms and dispatch only; never do the work yourself.`，注释 3-7 行同步，删掉 no claim means no delegation。
- 何时生效：新会话或 DSH reload 后注册的 systemPrompt section（`tba:delegation-rule`, order 10250）才会用新版；当前会话不会自动更新。
- 对实际交回动作的影响：无。两版 Child 句都是 `Child: details to file; last call send_message('lead','<path>;<claim>;<status>'), then end.`；note/ask 流程本来就不由 RULE 规定，而由 AGENTS.md:9 与 dispatch brief 规定。
