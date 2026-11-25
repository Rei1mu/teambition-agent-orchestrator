# a9：claim 全量下线只读审计

task_id: 6b05ad84bec171181b976a3f
项目: 6ae06170a7e3251f8323ead4（tba-cli，D:\dev\mcp）
结论：claim 不是单一字段，而是横跨本地台账、状态机、CLI/MCP 生命周期、聚合回复路由、事件/邮件水位、UI 文案和测试的一整套中间层。**不能一次性删除定义**；必须先建立 task_id 原语并迁移数据，再把 claim 入口降级为兼容 shim，最后清文件。

审计范围：全仓 grep `(?i)claim`。Rust 10 个文件 1014 行命中；docs 44 个 md 338 行命中；项目自有 JS 仅 `dsh-tba-bridge/index.js:255` 一条历史注释，`dsh-client-ui-chat-cost/**` 的 `claimed` 是 DSH 聊天 UI 通用词，非 tba claim 依赖。未改任何代码/配置/数据文件。

## 1. 仍依赖 claim 的模块 / 函数 / 命令

### 1.1 store.rs：本地台账本体与并发锁

- `src/store.rs:9-37` `Claim`：claim_id/task_id/task_name/project_id/stage_from/stage_to/agent/cwd/note/last_note/heartbeat_at/tasklist_from/question 仍承载本地生命周期。不能直接删：`ops`/`cmds`/`aggregator`/`mcp_server` 都按 Claim 结构取字段，远端 task 查询目前不提供 session/ask_at/tag/parent 的本地组合。
- `src/store.rs:76-102` `impl Claim`：`active/running/ended/heartbeat` 是防重复领、孤儿判定、聚合器候选过滤的入口。
- `src/store.rs:109-119, 330-358` `ClaimLock` + `lock_claims()`：`claims.lock` 保护「读台账→选任务→写台账」临界区（`src/ops.rs:1804`）。不能直接删：Teambition 没有 claim API，移除后两个 agent 可能同时领同一条队列任务，需要远端 CAS 或替代锁。
- `src/store.rs:201-261` `claims_path/load_claims/append_claim/save_claims`；`:264-307` `set_claim_stage/patch_claim/beat_claim`；`:313-328` `beat_agent`；`:360-387` `get_claim/find_active_claim/active_claims/reply_eligible_claims`。这些是全部状态迁移和汇总扫描的公共入口。
- `src/store.rs:423-445` `waits_dir/wait_touch/wait_drop/wait_age`：等待心跳文件 `waits/<claim_id>.wait` 仍按 claim_id 命名；`src/cmds.rs:2371`、`src/ops.rs:6480` 用它判「等待中断」。
- 可保留的 claim-free 替代：`TagBinding`（`src/store.rs:39-52`，tag-map.json）、`TaskState`（`:54-74`，task-state.json，键已是 task_id，含 session/uid/ask_at/tag/parent）、`lead-sessions/*.tasks.json`（`src/ops.rs:2657-2720`）。

### 1.2 ops.rs：状态机与生命周期核心

- 领取：`src/ops.rs:1757-1898` `claim()` 按队列列选任务、锁台账、写 Claim、移状态/移列；`:2976` `take()`、`:3102` `start_with_parent()` 也创建/复用 Claim。`claim_id = task_id` 已落地（`:1855-1856`），但记录本体仍是 Claim。
- 收尾：`:1901-1910` `close_claim()`、`:1913-1947` `upgrade_done_to_closed()`、`:2071-2114` `finish()`、`:5127-5143` `release()`、`:5107` `revert_to_queue()` 都从 `store.get_claim` 取 project/task/stage，再改远端状态和列，最后写回 claim。不能直接删：CLI `done/close/release`、MCP `complete_task/close_task/release_task`、聚合器回 1 都走这里。
- claimless 补丁：`:1978-2002` `marker_task_path/save_marker_task/load_marker_task` 写 `data/mail/<claim_id>.task`；`:2006-2050` `close_done_task_by_claim_marker()` 已能只改远端，但入口参数是 claim_id；`:2244-2337` `claimless_stage_fix/reap_claimless_terminal()`、`:3798-3849` `close_claimless_done_tasks()` 绕开台账扫终态列，是迁移可复用的基座。
- 外部收尾：`:2344-2379` `reap_external_done()` 用 `active_claims()` 找任务，再 `finish()`。
- 提问/继续/备注：`:3417-3559` `ask()/ask_with_report()`、`:4021-4075` `resume()`、`:3570-3583` `append_note()`、`:4082-4107` `inbox()` 均先 `get_claim(claim_id)`；ask 还 `patch_claim` 写 stage/question/last_note、`save_marker_task`。不能直接删：`tba ask/note/reply/inbox` 与邮件正文/「待回复」字段都取自 Claim。
- 邮件：`:3894-4020` `resend_mail/mail_body/mail_source_tag/mail_from_name/mail_subject/notify_by_mail` 签名为 `&Claim`；`:3527-3544` 水位写入用 claim_id 作 key（新 claim 下等于 task_id，旧记录可能不等）。
- 会话/子代理联动：`:3640-3691` `lead_start/find_active_lead`、`:3696-3717` `lead_report`、`:3729-3794` `lead_finalize_peers()` 仍遍历 `load_claims()` 找同会话/同 tag peer；`:3853-3877` `finalize_lead_on_cli_done/finalize_on_close` 是 CLI/wait 回 1 联动。
- 标签：`:4504-4529` `apply_agent_tag/find_active_claim_by_tag` 写 TaskState.tag 但仍按 Claim 过滤活动任务；`:4563-4589` `apply_agent_tag_reuse()` 用 Claim 做同 aN 去重。`:4531-4558` `task_id_for_agent_tag/record_task_tag_binding/fill_tag_binding_session_if_any` 已是 claim-free。
- 孤儿拦截：`:6459-6501` `blocking_orphans/orphan_waits/orphan_block_msg` 返回 `Vec<Claim>`，按 claim 的 project/agent/wait 文件判定。
- 已有远端替代原语：`:2586-2621` `task_complete(store, task_id)` 按 task_id 查远端、改「已完成」+移列；仅 `:2612-2615` 顺手同步 claim，迁移后要删这段。状态定义 `:187-202` `stage_kind`、`:702` `ensure_stages`、`:1289` `ensure_tasklists` 已是远端权威。

### 1.3 cmds.rs：CLI 命令与参数解析

- `src/cmds.rs:190-206` `display_task_id/resolve_claim_arg`：对外 task_id/aN，内部反解 claim_id；`:3140` 单测确认 aN 不读 claim，但其它命令仍反解。
- `src/cmds.rs:2148-2168` `Cmd::Claim`；`:2169-2201` `Cmd::Take`；`:2202-2205` 已废弃 `Cmd::Start`；`:2206-2269` `Cmd::Ask`；`:2333-2350` `Cmd::Reply`；`:2395-2420` `Cmd::Wait`；`:2422-2457` `Cmd::Events`；`:2462-2478` `Cmd::Note`；`:2529-2535` `mail resend`；`:2564-2596` `Cmd::Release/Done/Close` 全走 claim 解析或 claim 数据。
- `src/cmds.rs:1035-1074` `claim_and_print/Go` 仍以 claim 为领单结果；`:330-392` `run_wait_block` 是 wait 旧路径。
- `src/main.rs:252-259` `Claim`、`:260-267` `Take`、`:268-286` `Start`、`:308-334` `Ask`（字段名仍 `claim_id`）、`:347` `Reply`、`:361-380` `Wait`、`:382-391` `Events`、`:392-405` `Beat/Note`、`:427-446` `Release/Sweep/Done/Close` 定义都保留旧参数名，虽然 value_name 多为 task_id。

### 1.4 aggregator.rs：回复路由

- `src/aggregator.rs:77-233` `run_aggregator()`：`:84` `reply_eligible_claims()` 决定候选，`:114-118` 按 claim marker 分发邮件，`:163-223` 每 claim 轮询评论和 comment cursor。不能直接删：没有候选 task 集合就不会读评论/邮件，也不会 wake。
- `:258-278` pending 文件按 claim_id 命名；`:288-292` `notify` 记 events 用 claim_id、wake 用 task_id；`:300-330` `match_marker/extract_claim_marker/marker_id` 兼容历史 `[TB <clm-...>]`。
- `:432-535` `create_and_notify/handle_add_command/handle_pending_answer`、`:545-579` `handle_aggregate_nine`、`:583-623` `handle_message`、`:627-664` `dispatch_reply` 全部接收 `&Claim`；回 1 调 `lead_finalize_peers` + `close_claim`，非收尾调 `resume`。

### 1.5 mcp_server.rs：MCP 工具面

- `src/mcp_server.rs:106-114` `claim_task`、`:115-142` `take_task`、`:143-171` `start_task`、`:172-188` `ask_user`、`:189-206` `resume_task`、`:207-211` `beat_task`、`:212-221` `release_task`、`:222-226` `sweep_tasks`、`:227-241` `complete_task/close_task` 均经 claim 函数或直接 finish。
- `:319-349` `serve()` 启动聚合器；`:423-438` 退出时按 `active_claims()` 把本会话 running 任务 `release()`。不能直接删：MCP 会话结束的清理依赖 claim.agent。

### 1.6 其它輕依赖

- `src/events.rs:16-31` `Event.task_id` 仍带 `#[serde(alias="claim_id")]`，历史 events 只读兼容；`:43-47` events.jsonl 写入已经是 task_id。
- `src/mail.rs:439-506` 邮件水位已写 task-state.json，旧 `mail/<id>.uid` 只读；`:758` 注释仍说按 claim 分发，需改文案。
- `src/config.rs:86,96,106,207-208,333,371,417-418` `tasklist_claim`/DEFAULT_TASKLIST_CLAIM 是列名配置（「进行中」），不是台账；可保留但建议改名 `tasklist_doing` 避免误解。`:132` 注释仍讲 running claim 心跳，已过期。
- `src/ui.rs:2911` 等待参数说明写 `tba wait <claim>`；`:3203` 单测断言 GUI 文案不含旧 claim 命令（当前已通过）。GUI 本身无 claim 数据结构依赖。
- `dsh-tba-bridge/index.js:255` 仅注释说明 wake payload 不再有 claimId；无运行时依赖。`dsh-client-ui-chat-cost/**` 的 claim 是聊天客户端术语，不属于 tba claim。
- 文档：`docs/REFERENCE.md`（36 行，命令表/流程大量 claim_id）、`docs/流程图.md`（18 行，开工/交回/邮件 marker）、`tba记忆设计.md:127,196`、`docs/通用能力方案.md:171` 仍提 claim；其余 `docs/a8-state-cut-final-report.md` / `report-agent-*.md` 是历史报告元数据，可保留只读。

## 2. 命令、测试、磁盘文件清单

### 2.1 仍依赖 claim 的命令

- CLI：`tba claim`、`tba take`、`tba start`（隐藏）、`tba ask`、`tba reply`、`tba wait`、`tba events`、`tba note`、`tba mail resend`、`tba release`、`tba done`、`tba close`、`tba beat`（隐藏 no-op）、`tba sweep`（隐藏 no-op）；`go` / 裸 `sub` 内部领单也走 claim。
- MCP：`claim_task`、`take_task`、`start_task`、`ask_user`、`resume_task`、`beat_task`、`release_task`、`sweep_tasks`、`complete_task`、`close_task`。
- 已 claim-free 的替代入口：`tba task new --tag aN --text`（`src/ops.rs:2534`）、`tba task list`、`tba task complete <task_id>`（`src/ops.rs:2586`）、`tba get report <aN|task_id>`（`src/store.rs:808-838` tag-map）。

### 2.2 依赖 claim 的单测（file:line 为函数定义行）

- `src/ops.rs`（44 个，摘全量）：7059 task_id_for_agent_tag_is_claim_free；7088/7116/7139 agent_tag_dedupe_*；7197 watch_baseline_resets_when_claim_leaves_waiting；7300 tasklist_guidance_does_not_claim_missing_columns_when_query_failed；7318 external_done_by_detects_manual_completion；7349 claimless_stage_fix_only_when_terminal_list_and_stale_state；7598/7624/7642/7658/7689/7730/7757 lead_*；7830 close_claim_maps_active_and_done_states_to_closed；7852/7872/7886/7928/7958/7976/7995/8024/8045/8059/8088 finalize/reply/done 相关；8208/8334/8379/8498/8825/8955/8973/8989/9028/9062/9098 文案断言；9275/9316/9349/9550/9575/9584 孤儿/wake/marker/sweep。
- `src/cmds.rs`（5 个）：3140 ask_and_report_targets_resolve_a_n_without_claim；3150 subagent_brief_is_self_contained；3192 new_sub_session_detection_uses_session_history；3209 sub_startup_and_tagged_dispatch_reuse_same_lead；3250 sub_startup_closes_three_columns_only_for_new_session。
- `src/aggregator.rs`（9 个）：702 reply_one_closes_running_waiting_and_done；721 claimless_marker_extraction_and_reply_one_parse；739/754/807 done_claim_*；766/782 claimless_done_*；817 marker_routes_to_exactly_one_claim；833 match_marker_prefers_task_id_and_keeps_legacy_claim。
- `src/store.rs:995` tag_binding_survives_without_claims；`src/events.rs:124` recent_filters_by_claim_and_caps_count；`:140` old_lines_without_new_fields_load_with_defaults（含 claim_id alias 兼容）。

### 2.3 磁盘文件

- `C:\Users\user\tba\data\claims.jsonl`（当前存在）：Claim 台账本体，`src/store.rs:202-260` 读写。
- `C:\Users\user\tba\data\claims.lock`（当前存在）：领任务临界区锁，`src/store.rs:335-358`。
- `C:\Users\user\tba\data\waits\<claim_id>.wait`（当前目录为空，代码仍会写）：`src/store.rs:423-445`。
- `C:\Users\user\tba\data\mail\<claim_id>.task` / `<claim_id>.uid`（当前目录为空，代码仍写/读）：`src/ops.rs:1978-1993`、`src/mail.rs:455-506`。
- `C:\Users\user\tba\data\events.jsonl`（当前存在）：字段已是 task_id，但保留 claim_id alias，`src/events.rs:19-21`。
- `C:\Users\user\tba\data\task-state.json`（当前存在）：task_id 键，替代 session/ask_at/邮件水位/tag/parent，`src/store.rs:54-74, 717-748`。
- `C:\Users\user\tba\data\tag-map.json`（当前存在）：aN→task_id/session，claim-free，`src/store.rs:39-52, 808-838`。
- `C:\Users\user\tba\data\lead-sessions\*.json|*.tasks.json`（当前为空目录）：lead 绑定，claim-free 但当前 lead_start 仍用 Claim 查活动 lead，`src/ops.rs:2657-2720, 3595`。
- `C:\Users\user\tba\data\backup-20261027\claims.jsonl`：历史备份，只保留不参与运行。

## 3. 全量迁移路径与顺序

1. **先定远端权威状态机（不改行为）**：以 `STAGE_*`（`src/config.rs:14-25`） + `TASKLIST_WANT`（`:94-101`） + `ensure_stages`（`src/ops.rs:702`） + `ensure_tasklists`（`:1289`）为唯一权威；保留 `stage_kind` 的 `已解决=unset` 校正（`:187-202`）。所有新原语必须显式读 task_info → 校验当前 stage/list → move_task_if_changed → move_to_list。
2. **建立 task_id-keyed 本地运行时**：扩展 `TaskState`（`src/store.rs:54-74`）承接 Claim 的 session/agent、tag、ask_at、parent、last_note、cwd/项目缓存；保留 uid/uidvalidity。把 `waits/<id>.wait`、`mail/<id>.task` 的 key 统一为 task_id，保留旧 clm- 只读映射。新增 `migrate_claims_to_task_state`（离线命令或 sub 启动时一次性）把 claims.jsonl 逐行转成 task-state + marker 映射，产出 dry-run 报告后再删除旧文件。
3. **补远端 task_id 原语**：`task_take/task_start/task_done/task_close/task_release/task_resume/task_ask/task_note/task_inbox/task_status`。`task_complete`（`src/ops.rs:2586`）已可当 `task_close` 模板；`close_done_task_by_claim_marker`（`:2006`）可改名为 `close_done_task_by_task_id`。每个原语返回 `TaskRef`/`TaskView`，不再返回 `Claim`。
4. **CLI 切流**：`ask/note/reply/events/mail resend` 先去掉 `resolve_claim_arg`，只接受 task_id/aN；`done/close/release` 指向新原语；`inbox/status` 改为远端按阶段/列查询 + TaskState 过滤；`claim/take/start` 改为远端领取并写 TaskState，或隐藏退役并引导 `tba task new` / `tba take <task_id>`。`beat/sweep` 已 no-op，可直接删命令和字段。
5. **聚合器切流**：候选集合由 `reply_eligible_claims()` 改为「远端进行中/待回复/已解决 + TaskState 有 session/tag」；`CommentCursor` key 改 task_id；marker 只生成 `[TB <task_id>]`，旧 `[TB <clm-...>]` 通过迁移映射只读兼容；`dispatch_reply` 改调 `close_task_by_id` / `resume_task_by_id`；回 9 仍走 `bind_lead_task_id` + 单条 lead wake；lead 回 1 用远端 parentTaskId/TaskState.parent + tag 扫描 peers，不再 `load_claims()`。
6. **MCP 切流**：保留工具名兼容期，内部转发到步骤 3 的原语；`claim_task` 若无远端 CAS 则先标记 deprecated；`complete_task` / `close_task` 分别对应已解决/已完成，`release_task` 对应退回队列；`beat_task/sweep_tasks` 删除或保留空回执直到下一主版本。
7. **UI / 文案 / 文档**：`src/ui.rs:2911` 改 `tba wait <task_id>`；重生成 AGENTS/brief/workflow 文案（当前 `src/ops.rs:6716` 已写 aN/task_id）；重写 `docs/REFERENCE.md`、`docs/流程图.md`、`tba记忆设计.md` 的 claim 口径；历史报告保留但不作为操作依据。GUI 变更仍需用户自行验收（项目红线）。
8. **清理**：确认一轮无 task-state/events/wake 指向旧 claim 后，删除 `Claim`、`ClaimLock`、`claims.jsonl`、`claims.lock`、`waits/*.wait`、`mail/*.task|.uid` 写入路径；`events.rs` 的 `claim_id` alias 保留到下个主版本再删。更新/重写 61 个相关单测，保持全量 `cargo test` 通过。

## 4. 风险点

- **并发领取**：`claims.lock` 被删后，Teambition 没有 claim 原子操作；`move_task_if_changed` 是读后写，两个 agent 可能同时选中同一队列任务。需先加入「期望 stage/list + 写入后回读确认」的乐观并发，或定义服务端单据唯一入口。
- **旧 claim_id 不等于 task_id**：历史 events/mail marker/等待文件/marker 映射可能带 `clm-`。迁移必须先生成 clm→task_id 映射，否则老邮件回 1 找不到任务。当前 `claim()` 新建记录已令二者相等（`src/ops.rs:1855-1856`），但存量不能假设。
- **会话归属消失**：Claim.agent/cwd 现在决定「谁在干」「MCP 退出要退回哪些任务」「同 aN 去重」。TaskState 需要完整承接，否则聚合器会唤醒旧会话或退出时不清理。
- **回 1 联动范围**：`lead_finalize_peers` 当前遍历本地 claims；改成远端扫描后要处理 parentTaskId 缺失、同 tag 多任务、已归档任务，避免误收或漏收。
- **last_note / 邮件正文**：`mail_body/notify_by_mail` 依赖 Claim.last_note；切 task_id 后要把报告正文放进 TaskState 或直接随 ask 调用传参，否则手机端「待回复」字段和用户邮件会丢正文。
- **已解决仍可回后续**：`已解决=unset` 后同一 task 可继续收回复并派子任务；没有本地 claim 时必须靠 task-state.session + 远端状态定位会话，不能把「已解决」当终态忽略。
- **MCP 旧工具名**：`ask_user` 文档已提示可能唤醒旧会话；迁移期若继续让 MCP 调用 claim shim，会继续放大该风险。
- **测试面大**：仅 Rust 单测就有 61 个相关函数（ops 44 / cmds 5 / aggregator 9 / store 1 / events 2），加上 docs 与历史报告，建议按阶段跑测试，不要一次性全删后补。

## 5. 审计边界

本轮只读：未修改任何源码、配置、数据文件，未执行命令部署。结论基于当前工作区代码与 `C:\Users\user\tba\data` 实际文件。
