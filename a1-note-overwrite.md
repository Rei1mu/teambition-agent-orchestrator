# a1: 重构 note 写入为覆盖式

## 任务
把 `Ctx::append_task_note` 从「追加」改成「覆盖」：每次写入直接替换任务 note，不读旧内容、不拼时间戳、不加分隔线。简报和报告共用 note，后写覆盖前写。

## 改动（D:\dev\mcp，均已完成）

1. `src/ops.rs:1060` — `append_task_note` → `write_task_note`：
   - 删掉 `read_task_notes` 读旧 note、`chrono::Local::now()` 时间戳、`---` 分隔线和 `####` 标题拼接
   - 改为 `text.trim()` 非空校验后直接 `self.update_task_content(task_id, "", text)?`，返回 `text.to_string()`
   - 注释更新为覆盖语义（说明与 get report / lead report 共用 note、后写覆盖前写）

2. 所有调用点改名（4 处）：
   - `ops.rs:3224` ask 问题正文写入
   - `ops.rs:3289` 邮件发送失败提示写入
   - `ops.rs:3327` `append_note` 内部写入
   - `ops.rs:4860` 放弃任务时的备注写入

3. `ops.rs:3330` — `append_note` 返回文字 `"已追加到任务备注"` → `"已写入任务备注"`；前置注释 `把一段文字追加到` → `覆盖写入`

4. `ops.rs:3519` — lead_report 注释 `内容写进 lead task 备注` → `内容覆盖写进`

5. `src/main.rs:391` — Note 命令注释 `把会话记录 / 结论追加到任务备注（往后追加，不清空）` → `覆盖写入任务备注（每次整段替换）`

6. 单测检查：没有直接断言 `append_task_note` 追加语义的单测。`ops.rs:6811` 的「新需求该追加进旧 note」属于 `apply_agent_tag_reuse` 的 dedupe 合并逻辑（本地 patch_claim，不经过 write_task_note），与本改动无关，未改。

7. ask / report / lead_report 业务逻辑未动，只是调用覆盖版 write_task_note 后自然变覆盖。

## 验证
按 MSVC 环境跑 `cargo +stable-x86_64-pc-windows-msvc test --offline`（此 crate 无 lib target，去掉 `--lib`）：
- `test result: ok. 252 passed; 0 failed; 0 ignored`（tba bin）
- `tbagui` bin 0 tests，ok

## 提醒
`ops.rs:5853` / `5857` 的 workflow 提示文案仍有「写进任务备注（往后追加）」字样，属于 prompt 措辞、不在本次改动清单内（任务只要求改 main.rs:391 注释）。如需与覆盖语义完全一致，后续可单独改这两处文案。
