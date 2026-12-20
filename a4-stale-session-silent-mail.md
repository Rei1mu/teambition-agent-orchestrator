# a4 实施报告：旧会话看板归档 + 邮件只由 ask -q 发送

## 任务 2：旧会话任务归档 / lead 绑定

- lead 标题按源码核对为 `lead: <DSH_SESSION_ID>`（`lead_title()`），读取不到回落 agent 前 20 字。
- 新增 `ops::stale_session_task_refs(store)`：sub 启动时同步抓快照，依据 ① lead 标题里的 session_id ② `data/lead-sessions/*.json` 与 `*.tasks.json` ③ `task-state.json` 的 task→session；只选进行中/待回复/已解决（reply_eligible_claims），去重返回 `(task_id, project_id)`。必须在 `bind_lead_task_id` 之前抓，因为新会话 bind 会 `clear_stale_task_state`。
- 新增 `ops::move_tasks_to_closed_list(store, refs)`：只把任务挪到看板列「已完成」，不改工作流状态、不写本地 claim；列变化由 sub 循环里现有 `reap_external_done` / claimless 扫描接手改状态。单条失败只记消息。
- `cmds::subagent_watch`：bind 之前抓快照，用命名线程 `tba-stale-session-move` 后台批量挪列（catch_unwind 保护），不挡监听启动；失败只 eprintln。
- 新增 `ops::bind_lead_task_id_checked`：tagged dispatch 分支 best-effort 调用；命中缓存 id（created=false）时用 `Ctx::task_info` 校验远端存在性，查无此 id 则清掉本会话该项目绑定并重建。失败只 eprintln，不挡 `DISPATCH aN <task_id>` 回执。
- 删除未接线的 `ops::ensure_lead_for_session` 及仅服务它的 `active_leads_in_workspace` / `archive_stale_leads`；保留 `find_active_lead`（lead_start / lead_report 仍在用）。

## 任务 3：邮件只由真正提问发送

- `Cmd::Ask` 新增 `--silent`；`ask_with_report` 新增 `send_mail: bool` 参数，false 时跳过 IMAP 水位与 `notify_by_mail`，但状态/备注/`sync_reply_field` 照常。
- CLI：`send_mail = !done && !silent`，只有 `-q` 默认发邮件；stdout 明示本次是否发信。
- `lead_report` 改走 `ask_with_report(..., None, false)`：只写备注+转已解决+同步「待回复」字段，不发邮件；要用户拍板须另发 `ask -q`。
- `ask()` 包装函数保持 send_mail=true（aggregator 项目确认、mcp_server、wait 自动补问等真正提问路径不变）。
- 同步文案：`subagent_workflow_text`（--done --text 标注不发邮件、-q 才发）、`workflow_text_zh`（步骤 2/3/4 与 ask 调用姿势）、`claim_header`（ask --done 不发信、拍板另发 -q）、`ENTRY_BODY`（新增邮件规则行；避免既有「入口不含发邮件」断言）。
- 版本指纹：`Cargo.toml` / `Cargo.lock` 0.2.87 → 0.2.88；工作区 `AGENTS.md` 自动块 begin/end 标记与正文同步到 v0.2.88。未部署 exe。

## 改动函数清单

ops.rs：
- 新增 `lead_binding_path`、`bind_lead_task_id_checked`、`stale_session_task_refs`、`move_tasks_to_closed_list`
- 删除 `ensure_lead_for_session`、`active_leads_in_workspace`、`archive_stale_leads`
- 修改 `find_active_lead`（注释）、`ask`（包装参数）、`ask_with_report`（签名+邮件门控）、`lead_report`（静默）
- 文案 `subagent_workflow_text`、`workflow_text_zh`、`claim_header`、`ENTRY_BODY`
- 测试 `stale_session_task_refs_picks_only_other_sessions`（重写）、`ask_with_report_silent_still_moves_stage_and_note`（新增）、`mail_only_from_real_ask_question`（新增）、`lead_state_machine_matches_documented_rule`（改用 bind）

cmds.rs：
- `subagent_watch`（旧会话快照 + 后台挪列线程）
- `run` 的 `Cmd::Subagent` tagged dispatch 分支（checked bind，best-effort）
- `run` 的 `Cmd::Ask` 分支（silent / send_mail）
- 测试 `sub_startup_and_tagged_dispatch_reuse_same_lead`（重写）、tests 模块 import

main.rs：`Cmd::Ask` 新增 `silent` 字段。
其它：Cargo.toml、Cargo.lock、AGENTS.md 自动块。

## 编译/测试（MSVC + stable-x86_64-pc-windows-msvc + --offline）

`cargo build --release --offline` 末 5 行：
```
    |
    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis

warning: `tba-cli` (bin "tba") generated 12 warnings
    Finished `release` profile [optimized] target(s) in 15.37s
```

`cargo test --offline` 末 5 行：
```
test result: ok. 254 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.07s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-c2efdcc2f90110f3.exe)

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

编译 exit 0、测试 exit 0。12 条 warning 均为改动前既有（未使用函数/字段等），非本次引入。

## 验证要点

- 新增/改写的 4 个相关单测全部通过：`stale_session_task_refs_picks_only_other_sessions`、`ask_with_report_silent_still_moves_stage_and_note`、`mail_only_from_real_ask_question`、`sub_startup_and_tagged_dispatch_reuse_same_lead`。
- 既有入口块回归（不含「发邮件」、版本指纹只出现在标记行等）保持通过。
- 未执行任何部署/覆盖 exe。

---

# 追加需求：task new 子任务挂到当前 session 的 lead task

## 问题定位

- `task_new` 原本已调 `bind_lead_task_id` + `start_with_parent`，但绑定缓存指向的 lead 一旦被 `lead report` 转成「已解决」，Teambition 服务端拒绝 `parentTaskId`（ancestor task done），`start_with_parent` 回退成独立任务——子任务建到 lead 外面。

## 实现

- 新增 `ops::cached_lead_task_id` / `ops::lead_task_id_for_parent`：按 `DSH_SESSION_ID` 读 `data/lead-sessions/<session>.tasks.json`，定位当前会话在本项目的 lead task；只有本地 claim 存在且标题以 `lead:` 开头、状态仍活动（进行中/待回复）才当父。
- lead 已终态或本地已无 claim 时：eprintln 说明 → 清掉该会话该项目绑定 → `bind_lead_task_id` 新建活动 lead，**用新 lead id 作 parentTaskId**，子任务仍挂 lead 下。
- `task_new` 改用 `lead_task_id_for_parent(store, project)` 取父 id。
- 兜底：`store::TaskState` 新增 `parent: String`（serde default）。`start_with_parent` 无论远端挂父成功或被拒都在本地记 `parentTaskId`；`lead_finalize_peers` 在远端为空时用本地映射补上，回 1 联动收尾不漏。
- `clear_stale_task_state` 先快照 parent 映射、清空其它会话状态后写回，避免重建 lead 时丢父子关系。
- `bind_lead_task_id_checked` 的清缓存逻辑抽成 `clear_lead_binding`，两处共用。

## 可落地性

- 正常：session lead 活动 → parentTaskId=该 lead，服务端接受。
- 冲突：lead 已解决（ancestor done）→ 自动重建活动 lead 并挂到新 lead，旧已解决 lead 留档。
- 极端：远端仍拒绝 → 任务照常建出，本地记父关系并告警，lead 回 1 仍联动收尾。

## 追加改动函数清单

ops.rs：新增 `cached_lead_task_id`、`lead_task_id_for_parent`、`clear_lead_binding`、`record_local_parent`；改 `task_new`、`start_with_parent`、`lead_finalize_peers`、`clear_stale_task_state`、`bind_lead_task_id_checked`。
store.rs：`TaskState` 新增 `parent` 字段。
测试新增 `lead_task_id_for_parent_refreshes_done_lead`、`lead_finalize_uses_local_parent_when_remote_has_none`。

## 最终验证（覆盖追加需求）

`cargo test --offline` 末 5 行：
```
test result: ok. 256 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-c2efdcc2f90110f3.exe)

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

`cargo build --release --offline` 末 5 行：
```
    |
    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis

warning: `tba-cli` (bin "tba") generated 12 warnings
    Finished `release` profile [optimized] target(s) in 15.46s
```

均未部署 exe。
