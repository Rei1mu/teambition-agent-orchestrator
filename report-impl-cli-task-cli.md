# impl-cli 报告：tba task 命令 / 回9 汇总 / task_id 口径

claim: clm-18ea67f4bb97c190-0

## 改了哪些文件 / 函数

- **src/main.rs**
  - `Cmd::Go` / `Cmd::Start`：加 `hide = true`；字段保留只为兼容解析。
  - 新增 `Cmd::Task { action, project, tag, title, text, target }`（new / list / complete）。
  - `Cmd::Subagent.target`：去掉 claim_id，只收 task_id / 任务链接；`agent_tag` 文案改字面 aN。
  - `Cmd::Events.claim` 从 `--claim` 改为位置参数 `<task_id>`（与 impl-core 生成文案对齐）。
  - 各命令 help 用 `value_name = "task_id"`；doc 文案去掉 claim_id；`write_dispatch` 外的说明改 aN。
- **src/cmds.rs**
  - `run()` 无参默认：`Cmd::Go` → `Cmd::Subagent`（裸监听）。
  - `subagent_watch()`：不再 claim 单条任务、不再发 task-ready wake；启动时 `bind_lead_task_id` + `normalize_unfinished_lists` + `close_done_tasks_to_closed_list`；循环只做心跳 / `reap_external_done` / `sweep`，输出加短前缀。
  - 新增 `Cmd::Task` dispatch：`task_new` / `list_unfinished_tasks` / `task_complete`。
  - `Cmd::Go` / `Cmd::Start` arm：只打印废弃提示并 return。
  - `write_dispatch()`：tag 接受字面 aN（兼容 agent-N）。
  - 新增 `resolve_claim_arg()` / `display_task_id()`：内部 claim_id 与对外 task_id 互转。
  - 各 arm 打印统一 task_id；ask/reply/beat/note/wait/release/done/close/events 等均接受 task_id 参数。
- **src/aggregator.rs**
  - 新增 `is_aggregate_nine()` / `handle_aggregate_nine()`。
  - `handle_message()`：函数最前面拦 9。
  - `run_aggregator()`：claimless 邮件分支、多条评论合并分支两处旁路拦 9。
  - 新增单测 `nine_is_aggregate_action_not_plain_reply`。
- **src/mcp_server.rs**
  - `claim_task` / `take_task` / `start_task` / `ask_user` / `beat_task` / `complete_task` / `close_task` 输出改 task_id；工具协议参数名未改。
- **src/events.rs**：未改（内部 `Event.claim_id` 字段按规则保留）。

## 9 的拦截点

1. `handle_message()` 第一行（done 分支 / pending / add-command 之前）。
2. `run_aggregator()` 邮件 claimless marker 分支（原本直接 `write_wake_request`）。
3. `run_aggregator()` 多条评论合并 wake 分支（原本经 `handle_message` override 写 wake）。

命中后：跳过逐 claim wake、跳过 `dispatch_reply` resume；调用 `aggregate_unfinished_for_lead`，汇总压成单行，再经 `bind_lead_task_id` 找到 lead claim，只写一条 lead wake。

## 静态自查结果（未编译，按硬性规则留给 lead 统一编译）

- 五个目标文件大括号平衡 = 0，Rust-aware 扫描无首次负深度。
- 已核对 impl-core 落地签名：`task_new(store,project,title,text,tag)`、`TaskRef{task_id,title,project_id}`、`UnfinishedTask{id,title,note}`，调用点一致。
- 关键落点：cmds.rs:2041 Go stub / 2152 Task arm / 2245 Start stub / 568 绑定；aggregator.rs:137 旁路1 / 223 旁路2 / 579 主拦截；mcp_server.rs:106-166 输出。
- 未跑 `cargo build/test`（硬性规则：由 lead 统一编译）。

## 遗留风险

1. wake 的 payload.text 经 `events::summary(...,120)` 截断；未完成任务多时 lead 只看到前若干条。已把多行汇总压成单行缓解，120 字上限仍在。
2. ops.rs 生成的开工文案里仍有 claim_id 字样（属 impl-core 范围）；本次只清了 main/cmds/aggregator/mcp_server 的文案。
3. 多条评论同批含 9 时整批跳过逐条事件/wake；其他评论只推进水位，不单独唤醒。
4. `tba events <task_id>` 反解依赖本地台账；旧 claim 无台账时原样透传（仍能按内部 id 查历史事件）。
5. `write_dispatch` 的 payload 仍含 claim_id（内部 dispatch 文件，按规则保留）。
6. 未编译，实际编译错误以 lead 统一构建为准。
