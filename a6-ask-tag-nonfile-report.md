# a6: ask/get report 支持 aN + 取消详情文件 + claim-free 映射

task_id: 6b05a5ee7d3039df4eda8db7
项目: 6ae06170a7e3251f8323ead4 (tba-cli, D:\dev\mcp)
版本指纹: v0.2.88 -> v0.2.89（Cargo.toml + 工作区 AGENTS.md 已 refresh）

## 一、改动函数/位置清单

### src/store.rs
- 新增 `TagBinding { task_id, session_id, project_id, created_at }`（serde default）。
- 新增 `Store::tag_map_path / load_tag_map / save_tag_map`：data/tag-map.json，原子 tmp+rename（10 次重试），与 task-state.json 同策略。
- 新增 `Store::set_tag_binding`：tag -> task_id + session_id + project_id，覆盖写；保留已有 session/created_at。
- 新增 `Store::tag_binding`：按 tag 读绑定，**不读 claim**。
- 新增 `Store::fill_tag_binding_session`：子代理首次 ask 时按 task_id 回填 session_id。
- 新增单测 `tag_binding_survives_without_claims`：无 claims.jsonl 也能读写/回填/覆盖。

### src/ops.rs
- 新增 `task_id_for_agent_tag(store, tag)`：aN -> task_id 只查 tag-map.json，claim-free；非 aN 不误命中。
- 新增 `record_task_tag_binding` / `fill_tag_binding_session_if_any`。
- `task_new`：建任务后落 aN 映射；同 tag 复用增加「claim 台账已清理」时的 tag-map 兜底（有活动 claim 时仍走原去重）。
- `ask_with_report`：写完 TaskState.session 后回填 tag-map 的 session_id（子代理自己的 session 只有 ask 时拿得到）。
- `lead_task_id_for_parent`：删掉 `store.load_claims().any(...)` 有效性判断；绑定文件是唯一权威，claim 被清理不重建。
- 文案同步：`ENTRY_BODY`、`subagent_workflow_text`、`workflow_text_zh`、`claim_header`：
  - 取消详情文件；结论只写 1-3 行短文本（改了什么/怎么验），随 `tba ask <aN> --done --text` 整段覆盖任务备注。
  - 最后一条消息只发 `OK aN` / `FAIL aN`，不带 path、不带 task_id 长句。
  - ask / get report 目标可用 aN（data/tag-map.json，不依赖 claim）。
- 测试同步：`subagent_brief_uses_short_receipt`、`subagent_brief_uses_cli_ask_and_forbids_dsh_picker`、`lead_task_id_for_parent_uses_binding_even_without_claim`；新增 `task_id_for_agent_tag_is_claim_free`。

### src/cmds.rs
- `resolve_claim_arg`：aN 分支前置于 claim 查找，命中即返回 tag-map 的 task_id。
- 新增 `resolve_report_target` + 改 `get_report`：aN -> task_id，全程不读 claim。
- 测试：`ask_and_report_targets_resolve_a_n_without_claim`；`subagent_brief_is_self_contained` 改断言短回执。

### src/main.rs
- Ask / Get::Report 的 clap 帮助标注目标可为 aN。

### Cargo.toml / Cargo.lock / AGENTS.md
- 版本 0.2.89；用新构建的 `target\release\tba.exe refresh` 刷新自动块，指纹 v0.2.89。brief 本地通道 data/briefs 未改。

## 二、claim 现状查证（全仓 grep + 磁盘核验）

- 全仓 `grep claim`：src 内 954 处（ops.rs 633 / aggregator.rs 135 / cmds.rs 97 / store.rs 55 / mcp_server.rs 11 / main.rs 10 / config.rs 6 / events.rs 4 / ui.rs 2 / mail.rs 1）。Claim 结构、claims.jsonl、`tba done/close/release` 等生命周期命令仍全量存在。
- 本机 `C:\Users\user\tba\data\claims.jsonl` 实测存在，423347 字节 / 280 行；**不是空文件**，但按用户口径不再让它承载 aN 身份映射。
- lead_task_id 现状：`data/lead-sessions/<session>.tasks.json`（JSON 对象，project_id -> lead task_id），由 `bind_lead_task_id` 写、`cached_lead_task_id` 读；`data/lead-sessions/<session>.json` 由 `record_lead_session` 写 claim_id/task_id/project/agent/cwd。原来是文件存储，但 `lead_task_id_for_parent` 用 claim 是否存在判断绑定有效性——本轮已去掉该依赖。
- aN 现状：`task_new` 调 `apply_agent_tag` 写 `data/task-state.json` 的 `TaskState.tag`；`TaskState.session` 只在 `ask_with_report` 写。本机 task-state.json 里本任务 a6 的 session 为空，证实「建 task_id 时没绑子代理 session」的缺口。
- 新机制：`data/tag-map.json` 独立于 claim 存 aN -> task_id/session/project。建 task_id 时落 tag + 当前会话（能拿到就写），子代理首次 ask 回填它自己的 session_id；`tba ask <aN>` / `tba get report <aN>` 都只查这份映射。

### 未做的部分与原因
- 未全量删除 Claim 结构/claims.jsonl/生命周期命令（954 处引用、跨 ops/aggregator/mcp_server/store/ui）。任务要求的三条链路（ask <aN>、task new --tag、lead_task_id）已全部改为 claim-free；`ask_with_report` 的状态流转本身仍需 claim（这是既有阶段机设计，改它属于另一次全量迁移）。本轮若强删会破坏 259 个测试与命令兼容，故按「改依赖、不误删」处理。需要全量下线 claim 请另开子任务并给边界。

## 三、验证

MSVC 环境：`cargo +stable-x86_64-pc-windows-msvc test --offline` 与 `build --release --offline`。

test result（末行）：
```
test result: ok. 259 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.07s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

build result（末 5 行）：
```
    |
    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis

warning: `tba-cli` (bin "tba") generated 14 warnings
    Finished `release` profile [optimized] target(s) in 0.47s
```

- 未部署 exe（按要求）。仅用 target/release/tba.exe refresh 刷新了工作区 AGENTS.md。
- `grep` 校验：src 内 `OK aN <path>` / `FAIL aN <path>` / `详情写文件` 只剩「断言不该出现」的测试；AGENTS.md 指纹 v0.2.89。
