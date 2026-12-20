# a2: lead 标题统一为 session_id + 删 ask 无 claim 建 lead

## 任务
D:\dev\mcp 三块改动：lead 标题用 DSH_SESSION_ID；ask -q 无 claim 改报错；删 lead_question_title 及相关测试。

## 改动

### 1. lead 标题统一
- src/ops.rs:2547 新增 helper `lead_title()`：
  - 读 `DSH_SESSION_ID`，非空则 `lead: {sid}`
  - 读不到回落 `current_agent().chars().take(20)`
- 三处调用点改为 `lead_title()`：
  - `bind_lead_task_id`（原 2569）— 子任务挂 lead 时
  - `ensure_lead_for_session`（原 3480）— tba sub 启动时
  - `lead_report` 兜底（原 3520）— `None => lead_start(store, &lead_title())?.claim`
- 冲突后缀逻辑保留；`find_active_lead` 按 `lead:` 前缀匹配，未改

### 2. ask 无 claim 分支
- src/cmds.rs:2268-2295：`claim_id: None` 且非 `--off` 的整段建 lead 逻辑删掉，改成
  `return Err("ask 必须给 task_id：tba ask <task_id> -q \"...\"".into())`
- `--off` 分支保留不动

### 3. 删 lead_question_title
- src/ops.rs 删除 `lead_question_title()` 函数
- 删除测试 `ask_question_title_uses_lead_prefix_and_reuses`
- 测试 `lead_state_machine_matches_documented_rule` 里 `lead_question_title("拍板方案")` 改为字面字符串 `"lead: 拍板方案".to_string()`
- 全文 grep `lead_question_title`：0 残留

## 验证
MSVC 环境跑 `cargo +stable-x86_64-pc-windows-msvc test --offline`：
- test result: ok. 251 passed; 0 failed; 0 ignored（tba bin）
- tbagui bin 0 tests，ok
- 3 个既有 dead_code warning（store.rs new_id/beat_claim/session_age、ui.rs auto_clear_on_sub），与本次改动无关

## 备注
- 测试进程里 DSH_SESSION_ID 存在（f25fa8fb-...），lead_title() 会用它；测试通过说明各 lead 用例对新标题生成兼容
- 未改 `find_active_lead` 的 agent 过滤逻辑（仍按 agent 隔离，与标题内容无关）
