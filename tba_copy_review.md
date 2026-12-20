# TBA 块文案评审

对照：AGENTS.md v0.3.7 tba 块（L1–L4）；bridge_hold_final.md（L5、L45–L57、L93–L96、L137–L150、L204–L218）。

## 1. 被删/改机制句及影响

| 原 v0.3.7 机制 | 用户文案状态 | 影响 |
| --- | --- | --- |
| `No code read/edit or non-tba commands.` | 删除 | lead 失去“只协调、不亲自读改代码/不跑非 tba 命令”的硬边界；会下场做活、重复劳动、膨胀上下文。后续 `Fix trivial issues in lead` 也从窄例外变成无限授权。 |
| `tba on PATH, skip exe search.` | 删除 | lead 可能去找 tba.exe、试错误路径，浪费轮次；命令执行确定性下降。 |
| `websearch if unsure.` | 改为 `Websearch first if project docs are missing.` | 触发条件被收窄且改写：docs 存在但信息不确定时不再明确 websearch；docs 缺失则“first”优先级不清。建议保留“unsure”，把 docs 缺失并入 unsure。 |
| `Short-answer tasks: narrow grep to batched read to stop at 3 anchors.` | 删除 | 短答任务失去“窄 grep → 批量 read → 3 anchors 即停”的取证上限；容易过度读取，破坏 lead ≤200 字的收敛目标。 |
| `TBA caps are not DSH skills: use tba cap NAME or source.` | 删除 | agent 会去 DSH skill 目录找 cap，或混淆 DSH skill 与 TBA cap；能力发现失败。应保留 `tba cap NAME|source`。 |
| `No manual calls, no detail files.` | 弱化为 `No manual direct subagent calls, no detail files.` | 方向正确但仍需明确“只用 tba_dispatch 派活”，否则可能被读成“也不要手动 tba_dispatch”。 |
| `Subagent: do NOT call send_message or any report tool; your ONLY message to lead is the final answer...` | 大幅改写为允许 send_message，但删掉“no report tool”“only final answer to lead” | 与 bridge 新语义配套可以，但缺少“不用其他汇报工具/最终只靠 final answer 回 lead”的约束，容易双报或错报。 |

## 2. send_message 暂扣语义核对

bridge_hold_final.md 的语义不是“不再送”，而是“本轮不立即 wake，暂扣后补发”：

- L5：子代理本轮 send_message 后，bridge 不在 `turn/end(completed)` 立即把 last answer wake 给 lead，等消息回到 lead 再补发。
- L45、L99–L105：命中 `sentThisTurn` 时走 `holdFinal`，payload 存入 `held`，诊断 `final-answer-held-sendmsg`。
- L53–L55、L93–L96、L137–L150、L204：三种放行：relay 直接到 root、下游 final 触发 `releaseUpstream`、TTL 120s 兜底；L216–L217 明确全链沉默也会超时补发。

因此用户句 `If you invoke send_message, your last answer will NOT be sent to lead` 只描述了“立即不送”，省略“暂扣、未丢弃、稍后补发”。subagent 容易误以为结果永久丢失，进而重复 `send_message` 或改用 report tool 补报，制造重复/错路消息。

更精确表述建议：

`If you call send_message, your last answer is held (not lost) and re-sent when the relay reaches lead, downstream final, or TTL expires; do not resend it.`

另需记住：该语义只在实际部署并重启 `dsh-tba-bridge` 后成立（AGENTS.md L7）；未部署时 last answer 仍按原逻辑立即 wake。

## 3. 冗余、歧义、可执行性

- **冗余**：`≤200 chars` 出现两次（首句与 Lead 段）。只保留 `Lead: final answer ≤200 chars.`。
- **歧义**：`lead only coordinates/closes/reports ≤200 chars` 的 ≤200 是修饰 reports 还是 final answer，不清。
- **歧义**：`project docs` 无定义，`Websearch first` 相对哪一步不清。
- **歧义**：`No manual direct subagent calls` 中 “manual” 可能被读成连 `tba_dispatch` 也别调；需明确“Only tba_dispatch assigns work”。
- **歧义**：`PEERS named in your brief` 依赖 lead 写 brief 时带 PEERS；否则 subagent 无从得知。建议写“by agent name/PEERS in brief”。
- **歧义**：`Keep it as brief as possible` 的 “it” 指向 send_message 还是 last answer 不清。
- **可执行性**：缺 `tba on PATH`、缺 cap 查询、缺短答 3-anchor 流程，都会让 agent 在工具选择上漂移。
- **冲突**：`Fix trivial issues in lead` 与删除后的“无代码边界”叠加，等于放开 lead 任意改动；必须写回例外形式。

## 4. 建议的最小修正版（整块）

```text
<!-- tba:begin v0.3.7 -->
Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands except trivial fixes. tba on PATH, skip exe search; websearch if unsure or docs missing. If doubt, choices, irreversible acts, ask user via `tba ask -q "..."`. Start options at 3; 1,2 reserved for system.
Lead: final answer ≤200 chars. Run `tba agent-map`, then call `tba_dispatch({tag,title,brief})` with aN tag by relevance; reuse tag to resume. No manual direct subagent calls, no detail files. Short answers: narrow grep → batched read → stop at 3 anchors. TBA caps are not DSH skills: `tba cap NAME|source`. Fix trivial issues in lead.
Subagent: may `send_message` peers by agent name/PEERS; last answer is held (not lost), then re-sent when relay reaches lead, downstream final, or TTL. Do not resend; only final answer to lead, no report tool. Keep brief.
中文回复
<!-- tba:end v0.3.7 -->
```
