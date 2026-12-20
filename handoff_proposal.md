# 按角色 send_message 交接方案（待审核）

> 本文件仅为**审核稿**。不修改 AGENTS.md；得到明确同意后才由 lead 改动 generator 文案并重生成。

## 1. 核心机制

目标：让 subagent 之间按角色直接交接，lead 只做收口汇报，解决「subagent final answer 自动 wake lead 导致 lead 被反复触发调度/介入」的问题。

1. **派单时定角色**：lead 调用 `tba_dispatch({tag,title,brief})` 时，在 brief 中写入 `ROLE=<角色>` 与 `NEXT_AGENT=<下游 agent 名>`（以及交接所需的任务上下文/产物位置）。下游 agent 名由派单前的 `tba agent-map` 结果按相关性确定。
2. **完成即直发下游**：subagent 完成任务后，用 `send_message({ agent: NEXT_AGENT, message: ... })` 把结果/产物直接交给下游，交接在 subagent 之间闭环，不经 lead 中转。
3. **final answer 只回 DONE**：subagent 给 lead 的 final answer 内容固定为 `DONE`（可带一行产物指针）。runtime 在 subagent 结束时 wake lead 是**固定行为、无法从提示词层关闭**；因此改用提示词约定来消化它：lead 收到该 wake 后**不调度、不介入、不追问**，只把它当作完成信号记录，交接已由 send_message 完成。
4. **lead 职责收敛为收口**：lead 只在整条角色链结束、或需要向用户回报时输出汇总结论（≤200 字），不再承担中间派单/中转角色。

效果：runtime 的 wake 仍然存在，但被约定为「仅通知不动作」，从而消除 final answer 自动唤醒引发的无效调度；真正的信息流走 send_message 的按角色直连。

## 2. 拟改动的 AGENTS.md tba 块文案（逐条对照）

以下只列 tba 块内需要变更的句子；原文取自当前 `<!-- tba:begin v0.3.7 -->`（AGENTS.md 第 2 行）。

### 2.1 Subagent 条

【原文】
`Subagent: do NOT call send_message or any report tool; your ONLY message to lead is the final answer, keep it as brief as possible.`

【拟改为】
`Subagent: you MAY call send_message to hand off directly to NEXT_AGENT by role (ROLE/NEXT_AGENT are set in your brief); finish by sending results to NEXT_AGENT, then reply exactly DONE as your final answer to lead; keep the final answer to DONE only.`

### 2.2 Lead 条

【原文】
`Lead: last answer ≤200 chars.`

【拟改为】
`Lead: last answer ≤200 chars; you only close out and report — do NOT dispatch or intervene when woken by a subagent's final answer (DONE), the wake is a fixed runtime notice and the handoff has already been completed via send_message.`

### 2.3 新增：交接约定（插在 Lead 条与 Subagent 条之间或之后）

【原文】
（无，新增）

【拟改为】
`Handoff: on dispatch, lead writes ROLE=<role> and NEXT_AGENT=<agent> into the brief (choose by relevance from tba agent-map); a subagent sends its result straight to NEXT_AGENT via send_message({agent,message}) — lead does NOT relay; on a DONE wake lead records completion only, with no dispatch and no intervention.`

### 2.4 完整的拟改后 tba 块（便于审阅）

```text
<!-- tba:begin v0.3.7 -->
Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands. tba on PATH, skip exe search, websearch if unsure. If doubt, choices, irreversible acts, ask user via tba ask -q "...". Start options at 3; 1,2 reserved for system. New subagent: call tba_dispatch({tag,title,brief}) with aN tag; reuse the same tag to resume. No manual calls, no detail files. Before dispatch, run `tba agent-map` and assign by relevance. Handoff: on dispatch, lead writes ROLE=<role> and NEXT_AGENT=<agent> into the brief (choose by relevance from tba agent-map); a subagent sends its result straight to NEXT_AGENT via send_message({agent,message}) — lead does NOT relay; on a DONE wake lead records completion only, with no dispatch and no intervention. Short-answer tasks: narrow grep to batched read to stop at 3 anchors. TBA caps are not DSH skills: use tba cap NAME or source. Fix trivial issues in lead. Lead: last answer ≤200 chars; you only close out and report — do NOT dispatch or intervene when woken by a subagent's final answer (DONE), the wake is a fixed runtime notice and the handoff has already been completed via send_message. Subagent: you MAY call send_message to hand off directly to NEXT_AGENT by role (ROLE/NEXT_AGENT are set in your brief); finish by sending results to NEXT_AGENT, then reply exactly DONE as your final answer to lead; keep the final answer to DONE only.
中文回复
<!-- tba:end v0.3.7 -->
```

## 3. 范围声明

- 本方案仅写入 `D:\dev\mcp\handoff_proposal.md`，**不实际修改 AGENTS.md**。
- 按项目约定「修改 AGENTS.md generator 的任何文案前，必须先把拟改动文案提交给用户审核，得到明确同意后才能改」，待审核通过后再由 lead 落实改动并重生成。
