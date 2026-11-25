# tba sub sink route - read-only scout report (clm-18ea8cebb39b79d4-0)

## Conclusion: sink is not a symbol in code
Repo-wide grep for sink only hits D:/dev/mcp/Untitled-1.txt:62,65,66 (user spec). No Rust/JS function or module is named sink. The user means the tba sub reply/message channel, which today has two legs:
1. inbound (user -> lead): Teambition comments + email -> src/aggregator.rs -> src/ops.rs::post_wake_request HTTP POST /tba-bridge/wake -> dsh-tba-bridge/index.js injects into the DSH session.
2. outbound (lead -> user): tba ask / tba lead report -> lead task note + custom field 待回复 + email; plus bridge lead-mirror which mirrors lead final assistant text into 待回复.
QQ and other media mentioned in the spec are not implemented. Runtime checkout D:/dsh/resources/app.asar/dsh does not exist on this machine (Test-Path False).

## Exact paths and lines

### inbound
- src/aggregator.rs:76-235 run_aggregator(): mail 106-159 (5s, dispatched by [TB <claim_id>] marker), comments 161-221 (10s, per-claim watermark + dedupe), claimless mail 131-151.
- src/aggregator.rs:528-562 handle_message(): 548-560 parse_reply then write_wake_request (real wake point), 561 dispatch_reply.
- src/aggregator.rs:566-603 dispatch_reply(): reply 1 closes, waiting resumes; reply 9 has no special branch today.
- src/ops.rs:3615-3639 parse_reply(): 9 maps to ReplyAction::Custom(9) (test ops.rs:7345). ReplyAction at 3467-3507.
- src/ops.rs:22-26 write_wake_request() -> 44-85 post_wake_request(): token + waits/<claim>.session, loopback POST /tba-bridge/wake; payload 69-77; text is events::summary(cleaned,120) at 71 (truncated to 120 chars). fin early-return 52-53.
- dsh-tba-bridge/index.js:412-430 wakeHandler (loopback/token/json) -> 374-410 deliverOne -> 246-257 wakeText -> 43-80 deliver (live agent steer/send; dead session cold-resume; fallback root 390-409). Bridge uses only payload.text; payload.raw is ignored. Agent actually sees [tba 回复投递] + text + claim line + instruction at 255-256.
- Session binding: src/ops.rs:37-42 wake_session_id() reads waits/<claim>.session, written by ask_with_report at 2675-2687.
- tba sub body: src/cmds.rs:500-659 subagent_watch(); after claiming, 636-642 post_wake_request(kind=task-ready) to lead. Listener plugin dsh-tba-preset/tba-tool-serve.js:83-141 serve_start; serve list/kill routes live in bridge at dsh-tba-bridge/index.js:504-536.
- Installed copy C:/Users/user/tba/presets/dsh-tba-bridge/index.js has identical SHA-256 to source (FEEBDAB7...BFBB3); any bridge change must sync both and reload/restart DSH.

### outbound
- src/ops.rs:2601-2747 ask_with_report(): 2648-2658 question_body written to task note at 2659; 2727 notify_by_mail; 2743 sync_reply_field (custom field 待回复, helper 2557-2573, name at 2542); 2736-2739 records lead session.
- src/ops.rs:3217-3240 notify_by_mail -> 3140-3169 mail_body(); mail and 待回复 share this one body (see comment 2741-2743).
- src/ops.rs:2950-2968 lead_report(): 2966 report appended to lead note, 2967 ask(DONE_QUESTION at 2510-2514) -> 已解决 + mail/待回复.
- bridge bypass: dsh-tba-bridge/index.js:592-603 listens to root session assistant/message + turn/end, 122-140 flushLeadMirror spawns tba lead-mirror, lands in src/ops.rs:2803-2823 lead_mirror() (only updates 待回复, skips within 15s).

## Modification point 1: user replies with single digit 9
Primary intercept: src/aggregator.rs:528-562 handle_message(), branch BEFORE write_wake_request at 550-560.
- On parse_reply(text).0 == ReplyAction::Custom(9): skip per-claim wake at 550-560 and skip dispatch_reply at 561; consume the reply as a system action.
- Add a helper in src/ops.rs (near Ctx::list_tasks at 711-773 / close_tasks_in_lists at 1878-1917): one query for non-archived project tasks, exclude STAGE_DONE/STAGE_CLOSED (config.rs:14-18), subtasks and skill/mem states; return id + title; move each id to STAGE_DOING via Ctx::move_task_if_changed (pattern at 1911); then write exactly ONE wake to lead.
- Lead target: find_active_lead (ops.rs:2874-2879) -> claim_id; wake_session_id (37-42) or lead-sessions/<sid>.json (2782-2801) -> sessionId; write_wake_request with a merged 9 summary.
- Also patch two bypasses: aggregator.rs:131-151 (claimless marker writes wake directly) and 200-217 (merged multi-comment wake), otherwise 9 can still leak through as a normal reply.
- ops.rs:52-53 only early-returns fin, so 9 is unaffected there.

## Modification point 2: auto-append 剩余未完成task：N (N >= 1)
If this means lead -> user (spec Untitled-1.txt:65: 待回复 in bound lead task, or email), append the footer in src/ops.rs at two shared text builders:
- 2648-2658 question_body (task-note copy; lead_report 2966 note + 2967 ask flow both pass here);
- 3140-3169 mail_body() (used by notify_by_mail 3217-3240 and 待回复 field 2743: one change covers both).
Compute N with the same unfinished-task helper as point 1; omit footer when N < 1. No AGENTS.md or prompt edits required.
If instead it means every wake delivered by sink to lead, append in src/ops.rs:69-77 when building payload.text, AFTER events::summary(cleaned,120) at 71 or the footer gets truncated; bridge wakeText (index.js:246-257) wraps that text. The JS bridge cannot query Teambition, so count must be computed in Rust and passed in the payload.

## Is the agent layer truly unaware today?
No. parse_reply(9) is just Custom(9) and wakes the claim session as a normal reply; bridge at 255-256 explicitly tells the agent to reply + read events and decide what to do. To make it unaware, intercept 9 in the Rust aggregator (point 1) and append the count in the CLI text builders (point 2); no prompt changes needed.

## Suggested verification (not run: read-only task)
- cargo test --offline --lib aggregator ops in MSVC env; assert 9 produces no per-claim wake, exactly one lead wake, ids moved to 进行中, footer absent at N=0.
- node --check dsh-tba-bridge/index.js and its installed copy if bridge is touched; sync copy and restart/reload DSH.

## Build/test result lines
None: this was a read-only investigation; no compilation or tests were run.
