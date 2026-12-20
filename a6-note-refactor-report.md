# a6: note 重构 + bridge 从 note 读简报

task_id: note-refactor
项目: tba (D:\dev\mcp)
基于: a3-state-cut-audit.md
边界: 未碰 state / ask_at / tag（a5 并行处理）

## 1. 砍 note 写入点

- `src/ops.rs` ask_with_report：删掉邮件发送失败时写 note 的整段（含 `**⚠ 邮件通知没发出去**`），失败只留 stderr；提示文案改成「问题已写进「待回复」字段」。
- `src/ops.rs` `revert_to_queue` 去掉 `note: &str` 参数与 `write_task_note` 调用；`release` 不再拼 `**↩️ 任务退回队列**` 字符串。状态转 released + 移队列列已表达退回。
- aN tag 写 note 未动（a5 迁 TaskState.tag）。

## 2. 简化 ask 写 note 格式

- `ask_with_report`：删掉 `question_body` 与 `**📋 交付报告**` 标题拼接；
ote 只在传了报告时整段覆盖，内容 = 纯报告正文；没传报告时保留原 note（简报）。
- `unfin_suffix` 仍供邮件正文与 `sync_reply_field` 使用；问题仍走邮件 +「待回复」字段镜像，该镜像未改。

## 3. note 数据流统一

- 建任务：`task new --text` 写简报正文到 note（原有能力）。
- `tba sub <task_id> --tag aN`：`write_dispatch`（写 dispatch JSON）改为 `write_subagent_brief`，读出 note 里的简报正文当 body，拼上项目上下文/短协议生成完整简报，整段覆盖写回 note。
- `tba get report <task_id>`：读 note，未改。
- 结果：note 只放简报/报告，不放问题、tag、失败提示。

## 4. bridge 改从 note 读简报

同时改了两份（运行时 profile bundle 与仓库源）：
- `C:\Users\user\tba\presets\dsh-tba-bridge\index.js`（= `C:\Users\user\.dsh\profiles\desktop\node_modules\dsh-tba-bridge\index.js`）
- `D:\dev\mcp\dsh-tba-bridge\index.js`

改动：
- 删 `dispatchDir()` / `consumeDispatch()`，删 `node:fs` 的 `readdirSync, rmSync` 导入。
- 新增 `parseDispatchTaskId(prompt)`：正则 `^DISPATCH\s+a\d+\s+([^\s]+)` 从 subagent prompt 第一行取 task_id；顺带兼容旧格式末尾的 file 字段。
- 新增 `readBriefFromNote(taskId)`：仿 `flushLeadMirror` 的 `spawn('tba', ...)` 起子进程跑 `tba get report <task_id>`，pipe 收 stdout，15s 超时；空输出 / `(no report yet)` / 非零退出都算失败。
- `tools/pre-execute`：解析 task_id → 读 note → `exec.injectedTbaBrief = brief`；失败走 `DELEGATION_DENY`，diag phase 改 `brief-read` / `brief-denied`。
- `DELEGATION_DENY` 文案改成「先 tba task new --tag aN --text 简报，再 tba sub 拿回执；prompt 只贴 DISPATCH aN <task_id>」，不再提 dispatch 文件。
- `tools/execute` 的注入逻辑未动。

## 5. 入口文案与回执

- `ENTRY_BODY`（ops.rs）、`subagent_brief` 主代理那行、`subagent_workflow_text` 第 0 条、`workflow_text` 两条开工指引：`DISPATCH aN <task_id> <file>` → `DISPATCH aN <task_id>`；「简报文件」→「从任务备注读出」。
- `cmds.rs` sub 命令：`println!("DISPATCH {} {} {}", tag, task_id, path)` → 只打 `DISPATCH {tag} {task_id}`。
- 测试同步：`cmds.rs` 的 `write_dispatch_creates_json_with_full_brief` 改为纯函数 `subagent_brief_is_self_contained`（断言新回执文案），`write_dispatch_rejects_non_agent_tag` 改为 `write_subagent_brief_rejects_non_agent_tag`；`ops.rs` 入口/简报断言同步。

## 验证

- tba：`cargo +stable-x86_64-pc-windows-msvc test --offline` → `252 passed; 0 failed`（两次均通过，含与 a5 合并后的最终状态）。
- bridge：`ELECTRON_RUN_AS_NODE=1` + `D:\dsh\DeepSeek Harness.exe --check <index.js>` → 两份文件 `EXIT=0`。
- 残留检查：src 内 `write_dispatch` / `DISPATCH aN <task_id> <file>` / 邮件失败写 note / release 写 note 均无残留。
- `src/cmds.rs` 行尾被编辑工具改成 LF，已还原 CRLF（与仓库 autocrlf=true 一致），不影响编译。

## 未做

- note / bridge 之外的 state、ask_at、tag 一律未碰（a5 负责）。
