# TBA 第二版文案评审

对照：`tba_copy_review.md` 上轮结论；`AGENTS.md` v0.3.7 块（L1–L4）；`bridge_hold_final.md`（L45–L55、L201、L204、L214–L217）。

## 1. 语法 / 拼写 / 标点

- `docs missing.If doubt`：句号后缺空格，应为 `docs missing. If doubt`。
- `tba on PATH. websearch...`：`websearch` 在句号后小写；若拆句应写 `Websearch`，更短做法是合并为 `tba on PATH, skip exe search; websearch ...`。
- `project unsure`：表达不自然且指向不清；用 `unsure` 或 `unsure about the project`。
- `last answer will send to lead`：语态错误，应为 `last answer will be sent to lead`；`by system` 缺冠词且偏口语，建议 `by the system/bridge`。
- `(expect send_message)`：`expect` 用词/语法不对。若表条件写 `(after send_message)`；若表例外写 `except send_message`。当前会被误读为“期待 send_message”。
- `) ,keep`：逗号前有空格、逗号后无空格，应为 `), keep`。
- `peers;  last`：分号后双空格，改单空格。

## 2. TBA caps 与机制句齐全度

- **用户明确不要**：`TBA caps are not DSH skills: use tba cap NAME or source.` 保留删除，不恢复；DSH skill 目录误查的影响用户已接受。
- **删除/未恢复**：`skip exe search`。第二版只留 `tba on PATH.`，仍可能去找 `tba.exe`/试错路径；应保留 `skip exe search`。
- **改写风险**：`websearch if unsure` 改成 `websearch if project unsure or docs missing`，既漏掉通用 unsure，又引入不自然短语；建议 `websearch if unsure or docs missing`。
- **已具备**：`lead coordinates/closes/reports only`、`No code read/edit ... except trivial fixes`、`ask via tba ask`、`Start options at 3`、`tba_dispatch` + aN tag + reuse tag、`No manual direct subagent calls, no detail files`、`tba agent-map` by relevance、`Fix trivial issues in lead`、`Lead: final answer ≤200 chars`。
- **用户明确不要**：`Short answers: narrow grep → batched read → stop at 3 anchors.` 保留删除，不恢复。
- **新语义替代**：原 v0.3.7 的 `do NOT call send_message or any report tool; your ONLY message to lead is the final answer` 在允许 `send_message` 后，agent 只需知道稳定契约：system 自动转发 last answer；`send_message` 仅用于 peer 协作。held/TTL、`no report tool` 及本轮是否延后都不写进 prompt。
- **遗留歧义**：`No manual direct subagent calls` 仍可能被读成“连 tba_dispatch 也别调”；可写 `Only tba_dispatch assigns work`。

## 3. Subagent 句与 bridge 暂扣语义

当前句 `last answer will send to lead by system (expect send_message)` 不准确：
- `will send` 把结果说成正常/立即发送，没表达 bridge 在 `sentThisTurn` 命中后 `holdFinal` 暂扣（L45）。
- 没表达 `held (not lost)`、稍后补发、不要重发；bridge 放行条件是 relay 到 root、下游 final、TTL 兜底（L53–L55），全链沉默也会超时补发（L204、L217）。
- `(expect send_message)` 没表达“因 send_message 触发暂扣”，且 `expect` 语义错误。

但 prompt 要写清行为契约：system 会把 last answer 自动转发给 lead；一旦调用 `send_message`，本轮 last answer 就不会被自动转发。内部 held/TTL 和你审核后要改的代码层不写进 prompt。更精确短句：

`Subagent: system auto-forwards your last answer unless you send_message to peers; keep the last answer brief.`

代码层断言：本轮 turn/end 后不立即 wake，bridge 调用 `holdFinal` 等 relay 回 lead / 下游 final / TTL 到期再投递（L45、L53–L55、L204、L217）。该段保留供审核后直接改代码层，prompt 不描述该行为。

结论：subagent 用 `send_message` 只做 peer 协作；正常 last answer 由 system 自动转发给 lead，但用了 `send_message` 后本轮 last answer 不会自动转发。subagent 只需产出 last answer 并结束（done），不负责投递。

## 4. `keep it brief` 指代不清

- `keep it as brief as possible` 中 `it` 可能指 `send_message`、`last answer` 或整段回复；应写 `Keep the last answer brief`，若也约束协作消息则写 `Keep messages and the last answer brief`。

## 5. 最小修正版整块

```text
<!-- tba:begin v0.3.7 -->
Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands except trivial fixes. tba on PATH, skip exe search; websearch if unsure or docs missing. If doubt, choices, irreversible acts, ask user via `tba ask -q "..."`. Start options at 3; 1,2 reserved for system.

Lead: final answer ≤200 chars. Run `tba agent-map`, then call `tba_dispatch({tag,title,brief})` with aN tag by relevance; reuse tag to resume. No manual direct subagent calls, no detail files. Fix trivial issues in lead.

Subagent: system auto-forwards your last answer unless you `send_message` to peers; keep the last answer brief.
中文回复
<!-- tba:end v0.3.7 -->
```
