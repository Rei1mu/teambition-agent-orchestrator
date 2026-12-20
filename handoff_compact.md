【原文-block】
```text
<!-- tba:begin v0.3.7 -->
Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands. tba on PATH, skip exe search, websearch if unsure. If doubt, choices, irreversible acts, ask user via tba ask -q "...". Start options at 3; 1,2 reserved for system. New subagent: call tba_dispatch({tag,title,brief}) with aN tag; reuse the same tag to resume. No manual calls, no detail files. Before dispatch, run `tba agent-map` and assign by relevance. Short-answer tasks: narrow grep to batched read to stop at 3 anchors. TBA caps are not DSH skills: use tba cap NAME or source. Fix trivial issues in lead. Lead: last answer ≤200 chars. Subagent: do NOT call send_message or any report tool; your ONLY message to lead is the final answer, keep it as brief as possible.
中文回复
<!-- tba:end v0.3.7 -->
```

【精简后-block】
```text
<!-- tba:begin v0.3.7 -->
Delegate all to subagents; lead only coordinates/closes/reports ≤200 chars. No code read/edit or non-tba commands. tba on PATH, skip exe search, websearch if unsure. Doubt/choices/irreversible: tba ask -q "..." (start 3; 1,2=system). `tba agent-map` by relevance; tba_dispatch({tag:"aN",title,brief}) with brief ROLE/NEXT_AGENT for any chain, reuse tag, no manual calls/detail files; subagent → NEXT_AGENT via send_message if set, final answer DONE only; DONE wake notice-only—lead no dispatch/intervene. Short answers: narrow grep → batched read → stop at 3 anchors. Use `tba cap NAME|source`, not DSH skills. Fix trivial issues in lead.
中文回复
<!-- tba:end v0.3.7 -->
```

【字数对比】
- 统计口径：Unicode 码点；含 `<!-- tba:begin/end -->` 标记行与换行；原块取自 `D:\dev\mcp\AGENTS.md`。
- 原 v0.3.7 tba 块：832 字符。
- 精简后 tba 块：695 字符。
- 差值：减少 137 字符（16.47%）。

【整合说明】
- 交接语义压缩进 `tba_dispatch`/subagent/wake 同一句，无独立 Handoff 段；`ROLE`/`NEXT_AGENT` 是 brief 内通用占位，任意角色链均可套用。
- 保留机制：delegate all to subagents、tba on PATH、`tba_dispatch({tag:"aN",title,brief})` + tag 复用、`tba agent-map`、短答 3 anchors、`tba cap`、lead 收口 ≤200 字、subagent final answer 仅 DONE 且可 send_message 直发 `NEXT_AGENT`、DONE wake 仅通知不动作。
- 本任务仅写入 `D:\dev\mcp\handoff_compact.md`；`AGENTS.md` 保持原样。
