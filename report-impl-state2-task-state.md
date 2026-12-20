# 顶部后台监听计数适配新 registry — impl-state2 回报

claim_id: clm-18ea81716b76986c-0
负责文件: src/store.rs、src/mail.rs、src/events.rs

## 改了什么

### src/store.rs
- 新增导出结构：
  `#[derive(Debug, Clone, Serialize, Deserialize, Default)] pub struct TaskState { #[serde(default)] pub session: String, #[serde(default)] pub uid: u64, #[serde(default)] pub uidvalidity: u32 }`
- 新增 API（签名）：
  - `pub fn task_state_path(&self) -> PathBuf` → `Store.root/task-state.json`（Store.root 已是 data 目录，即 data/task-state.json，不重复拼 data/）
  - `pub fn load_task_states(&self) -> HashMap<String, TaskState>`
  - `pub fn save_task_states(&self, states: &HashMap<String, TaskState>) -> Result<(), String>`
  - `pub fn task_state(&self, task_id: &str) -> Option<TaskState>`
  - `pub fn update_task_state<F>(&self, task_id: &str, f: F) -> Result<(), String> where F: FnOnce(&mut TaskState)`
  - `pub fn clear_task_states(&self) -> Result<(), String>`
- save 走 `.task-state.json.tmp` + rename（Windows 共享冲突重试 10 次）；load 读不到或 JSON 坏掉返回空表。
- 新增 3 个不联网单测：roundtrip+clear、坏文件当空表、缺字段走 Default。

### src/mail.rs
- 水位读写改以 task_id 为键，落盘到 task-state 的 `uid`/`uidvalidity`；签名保持不变，ops.rs 调用点无需改形状。
- 改动函数：
  - `save_watermark(root: &Path, task_id: &str, wm: &Watermark)`：改调 `Store::update_task_state`，不再写 mail/<id>.uid。
  - `load_watermark(root: &Path, task_id: &str) -> Option<Watermark>`：先读 `Store::task_state`；uid=0 时回落旧文件。
  - `MailScan::begin_round` UIDVALIDITY 比较改走 `validity_matches`，兼容 `-`/旧非数字值，邮箱重建仍作废水位。
  - 新增私有辅助：`legacy_watermark_path`、`validity_number`、`validity_text`、`validity_matches`。
  - 单测：`watermark_roundtrips_through_task_state`、`legacy_uid_file_is_read_without_rewriting`、`validity_matches_unknown_and_rejects_mailbox_rebuild`；旧文件只读兼容且不会触发迁移写入。
- 顺手把 `poll_all` 注释里的 `[TB <claim_id>]` 改为 `[TB <task_id>]`（仅注释）。

### src/events.rs
- 仅在 `Event.claim_id` 上方加注释：字段名和序列化格式不变，现在值就是 Teambition task_id，历史 clm-... 只读兼容。无 API/行为改动。

## 怎么验 / 验证结果

按要求**未跑 cargo**，因此没有编译/单测执行结果。已做静态检查：

1. `rustfmt --check --edition 2021 src/store.rs src/mail.rs src/events.rs`
   - 解析三个文件成功；退出码 1 是改动前就存在的格式 diff（如 `ImapSession { cfg, s: None, ... }`、`bracket_value` 长行）。本次新增代码已被逐段对齐 rustfmt，过滤检查无新增代码 diff。
   - 输出最后 5 行：
     ```
     +        .unwrap_or("")
     +        .trim();
          let mut out: String = first.chars().take(limit).collect();
          if first.chars().count() > limit {
              out.push('…');
     ```
2. `git diff --check -- src/store.rs src/mail.rs src/events.rs 2>$null` → `EXIT=0`
3. `git diff --numstat -- src/store.rs src/mail.rs src/events.rs`：
   - `src/events.rs`: +2 -0
   - `src/mail.rs`: +92 -18
   - `src/store.rs`: +150 -2（其中注释/`reply_eligible_claims` 是接手前工作区已有改动，未回退）
4. 任务备注已写：`tba note clm-18ea81716b76986c-0 --text ...` → `已追加到任务备注`（exit 0）。

## 待主代理统一编译注意

- 其他 agent 的 ops.rs/aggregator 调用点保持不变即可：`save_watermark(&store.root, task_id, &wm)` / `load_watermark(&store.root, task_id)`。
- 换 lead session 时由 ops/CLI 侧调用 `store.clear_task_states()` 清整表；本任务只提供 API。
- 没有提问，也没有做 done/close。
