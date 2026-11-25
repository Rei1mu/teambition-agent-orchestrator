# a10：取消自动领单 + task_id-only marker + sub lead 启动顺序修复

task_id: 6b05b0512eed596d1fe309de
项目: 6ae06170a7e3251f8323ead4（tba-cli，D:\dev\mcp）
范围：按用户澄清实施最小改动。未部署 exe；未做 GUI/UI 自动验收。

## 1. 结论

- tba 不再自动领任务：`claim()`、`Cmd::Claim`、MCP `claim_task`、`go()` / `claim_and_print()` / `create --go` 的自动领单段已删除。所有用户入口只按 task_id / aN 显式操作。
- `claims.lock` 代码路径已删除，实际文件 `C:\Users\user\tba\data\claims.lock` 已删除（EXISTS=False）。
- 邮件 marker 只用 `[TB <task_id>]`：删除 `match_marker` 的 `claim_id` 分支、`events.rs` 的 `claim_id` serde alias、`waits/<id>.wait` 与 `mail/<id>.task|.uid` 的 claim_id 命名口径；不做旧 clm 映射兼容。
- sub 启动顺序已按追加要求重排：先判断当前 session 是否已有 lead task；没有才把进行中/待回复/已解决任务批量挪到「已完成」列（不改状态）；有则不动列；最后绑定/创建 lead task 并在 stdout/stderr 明确打印 task_id。

## 2. 改动函数与文件

### src/ops.rs

- 删除：`NO_TASK_PREFIX`、`BLOCKED_PREFIX`、`claim()`（自动队列领取）、`GoOutcome`、`go()`、`claim_header()`、`blocking_orphans()`、`orphan_waits()`、`orphan_block_msg()`、`stale_session_task_refs()`、`move_tasks_to_closed_list()`。
- 新增：`has_lead_task_for_session(store, project_id)`：先查本地绑定并远端校验标题前缀，再扫远端进行中/待回复/已解决阶段；只认当前 session 的 `lead:` 标题，不按 session_id 过滤其它任务。
- 新增：`archive_active_tasks_to_closed_list(store, project_id)`：对进行中/待回复/已解决阶段的任务逐条调 `move_task_to_list_cached()` 挪到看板列「已完成」，只改列、不改工作流状态；单条失败只记消息。
- 修改：`bind_lead_task_id_checked()`：缓存 id 不再只查存在性；要求远端 task 标题含 `lead:` 且状态不是「已完成」，否则清绑定并重建。
- 修改：`marker_task_path()` / `save_marker_task()` / `load_marker_task()`：文件键从 claim_id 改为 task_id；`save_marker_task(store, task_id, project_id)` 由 4 参变 2 参。
- 修改：`close_done_task_by_claim_marker()` → `close_done_task_by_task_id()`：只接受 task_id；marker 为空时才从邮件原文抽任务链接；不做 clm 映射。
- 修改：`ask_with_report()`：`save_watermark` 与 marker 映射都按 `claim.task_id` 写。
- 修改：`wait()` 参数与内部键全部改为 `task_id`（事件、wake、等待心跳、邮件水位均按 task_id）。
- 修改：`task_complete()` / `reap_external_done()` 的等待文件清理按 `task_id`。
- 删除单测：`go_header_tells_agent_to_hand_back_first`、`orphan_wait_detects_stopped_heartbeat`、`blocking_orphans_skip_bypasses_guard`、`stale_session_task_refs_picks_only_other_sessions`。
- 更新单测：`marker_task_mapping_survives_clean_reply_one` 按 task_id 写/读 marker。

### src/store.rs

- 删除 `ClaimLock` 与 `Store::lock_claims()`；不再产生 `claims.lock`。
- `wait_touch()` / `wait_drop()` / `wait_age()` 参数与文件键改为 `task_id`，注释明确不做旧 claim_id 兼容。

### src/cmds.rs

- 删除 `claim_and_print()`；`create --go` / 无参数自举改为打印「下一步：tba task list / tba task new / tba sub」，不再领任务。
- 删除 `Cmd::Claim` 分支；所有相关文案删除「当场领任务」。
- `resolve_claim_arg()` → `resolve_task_target()`：只接受 task_id 或 aN/tag-map，不做 clm/claim_id 反查。`display_task_id()` 变为 task_id 直返。
- `subagent_watch()` 启动顺序重排（见第 3 节）；用 `bind_lead_task_id_checked()`，并 `println!("lead_task_id: {lead_task_id}")` + `eprintln!` 双通道打印。失败时打印 `lead_task_id: NONE` 与原因后继续监听。
- `Cmd::Inbox` 的等待中断判定按 `c.task_id`。
- 更新 `ask_and_report_targets_resolve_a_n_without_claim` 调用新解析函数。

### src/main.rs

- 删除 `Cmd::Claim` 变体（`tba claim` 不再存在）。

### src/aggregator.rs

- `match_marker()` 只匹配 `[TB <task_id>]`，删除 `c.claim_id != c.task_id` 的历史兼容分支。
- `extract_claim_marker()` → `extract_task_marker()`；`marker_id()` → `task_id_from_marker()`。
- 无本地领取记录的邮件回 1 调 `close_done_task_by_task_id()`；事件、wake 全按 marker 中的 task_id。
- 单测：删除旧 clm marker 命中断言，改为断言旧 clm marker 不命中；claimless 测试统一用 task_id 作为 marker/waits/events key。

### src/events.rs / src/mcp_server.rs

- `Event.task_id` 删除 `#[serde(alias="claim_id")]`；旧 claim_id 行直接忽略（单测已断言）。
- 删除 MCP `claim_task` 分发分支；`take_task` 等显式按 task_id 的工具保留。

## 3. sub 启动顺序（用户追加要求）

1. `has_lead_task_for_session(store, project_id)`：在 bind / create 之前判断当前 session 是否已有 lead task。
2. 若没有 lead task：`archive_active_tasks_to_closed_list()` 把「进行中」「待回复」「已解决」阶段的 task 批量挪到看板列「已完成」，**不改工作流状态**。
3. 若已有 lead task：不转移任何列。
4. `bind_lead_task_id_checked()` 绑定/创建 lead task；远端校验失效则重建；stdout 打印 `lead_task_id: <id>`，stderr 打印「新建 / 已校验远端并复用」。

已删除 a4 时代的 `stale_session_task_refs()` 快照与后台挪列线程，不再按 session_id 过滤旧会话任务；两段逻辑不并存。

## 4. 验证

MSVC 环境：PATH 前置 VS MSVC bin，LIB 设 MSVC lib + `D:\d\winsdk_libs`。

`cargo +stable-x86_64-pc-windows-msvc build --release --offline`：exit 0，末行 `Finished `release` profile [optimized] target(s) in 15.60s`（14 条既有 dead_code warning）。

`cargo +stable-x86_64-pc-windows-msvc test --offline`：exit 0，末 5 行：
```
test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-*.exe)

running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

残留检查：源码中已无 `claim_and_print` / `pub fn claim(` / `Cmd::Claim` / `claim_task` / `lock_claims` / `ClaimLock` / `claims.lock` / `extract_claim_marker` / `close_done_task_by_claim_marker` / `stale_session_task_refs` / `move_tasks_to_closed_list`。
磁盘检查：`C:\Users\user\tba\data\claims.lock` 已删除且 EXISTS=False。
部署状态：初版验证时未部署；用户同意后已按第 6 节部署。

## 5. 风险与已知后果

- 旧脚本若仍传 `clm-...` id，会被当普通 task_id 处理，远端查不到即报错；这是用户要求的「不做旧 clm 映射兼容」。
- `tba claim` / MCP `claim_task` 已移除，依赖自动领单的流程需改为 `tba task list` + 显式 task_id 操作，或 `tba task new --tag aN` 建任务。
- 新会话首次 sub 且当前 session 没有 lead task 时，会把所有活动阶段任务挪到「已完成」列（状态不变）。这是用户覆盖 a4 口径后的明确行为。
- 若 lead task 绑定/创建失败，sub 仍继续监听，但 stdout 会打印 `lead_task_id: NONE`、stderr 打印原因，便于发现。
- GUI/视觉交互未自动验收，遵循项目红线由用户自行确认。

## 6. 部署记录（用户同意后追加）

- 重新编译：`cargo +stable-x86_64-pc-windows-msvc build --release --offline`，BUILD_EXIT=0，末行 `Finished release profile [optimized] target(s) in 16.94s`。
- 停止进程：`Stop-Process -Force` 停掉运行中的 `tba.exe`（PID 28864）；无 tbagui 进程。
- 复制：`Copy-Item target/release/tba.exe C:\Users\user\tba\tba.exe -Force`、`Copy-Item target/release/tbagui.exe C:\Users\user\tba\tbagui.exe -Force`，COPY=OK。
- SHA256 核对（SRC == DST）：
  - `tba.exe` `C9A2595107C14018E47678B4146B3CC256CC065FD1C72729A56D1AFBB58A2AD0`
  - `tbagui.exe` `C9066689A5E7547D15B1F2E49A24DD53EB86D24FC70D7506C1ED2A16186E6075`
- 版本验证：`tba --version` → `tba 0.2.89`，退出码 0。
- `C:\Users\user\tba\data\claims.lock` 不存在（EXISTS=False）。
- 按指令未运行 `tba sub` / `tba lead report` / `tba ask`，避免触发挪列或邮件。

