# tba clear / 自动 clear（agent-2）实施报告

## 范围与原则
- 只改 `src/cmds.rs` 和 `src/ui.rs`。
- 未重复添加主代理已经完成的 `Cmd::Clear`、`Cmd::Clear => clear(&store)?`、`ops::post_clear_request`；未修改这三处已有实现。
- 未改 bridge JS。

## 改动

### 1. `tba clear`
- `src/cmds.rs:920`：新增 `fn clear(store: &Store) -> Result<(), String>`，调用 `post_clear_request(&store.root)`，成功后打印 `已请求清空当前 DSH lead 会话上下文`。
- 复用主代理已加的 `Cmd::Clear` dispatch（`src/cmds.rs:2942` 附近）与 `ops::post_clear_request`（`src/ops.rs:88`）。

### 2. UI 偏好与 App 接线
- `src/ui.rs:76`：`UiPrefs` 新增 `auto_clear_on_sub: bool`，`#[serde(default)]`，默认 `false`（`src/ui.rs:88`）；落盘文件仍是 `data/ui.toml`。
- `src/ui.rs:105`：新增 `pub(crate) fn auto_clear_on_sub(store: &Store) -> bool`，给裸 sub 只读开关，不暴露整个 UiPrefs。
- `src/ui.rs:248`：`App` 新增 `auto_clear_on_sub` 字段；`App::new` 在 `src/ui.rs:611` 从 prefs 读入。
- `src/ui.rs:2768`：设置页 `draw_settings` 增加一行 Checkbox「领任务前上下文过高时自动 clear」。`resp.changed()` 时立即写回 `UiPrefs`，同时保留当前字号和字体；hover 文案说明阈值 30000 与失败只告警。
- 所有已有 `save_prefs` 的 UiPrefs 字面量都补了新字段，切换字号/字体不会把开关误写回默认值。
- `src/ui.rs:3432`：字体偏好测试顺带覆盖开关读回、App 初始化接线、老 ui.toml 缺字段默认关。

### 3. 裸 sub 领任务前自动 clear
- `src/cmds.rs:1194`：`AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD = 30_000`；`current_session_needs_auto_clear(buckets)` 只读 `uncachedInputTokens`，严格 `> 30000` 返回 true；缺字段/非数字/只高 cacheRead 都返回 false。
- `src/cmds.rs:531`：`subagent_watch` 在 `post_wake_request` 前：
  1. 读 `crate::ui::auto_clear_on_sub(store)`；关则完全跳过。
  2. 用 `DSH_SESSION_ID` 与现有 `agent_map_cache_dir()` 定位当前会话投影，依次尝试 `<sid>.json` / `session-<bare>.json` / `<bare>.json`。
  3. 取 `/record/rows/tokenUsage/val/last/buckets`，命中阈值则 `post_clear_request(&store.root)`。
  4. clear 成功/失败都只 `eprintln!`，之后继续发 wake；读不到投影也静默跳过，不挡派活。
- `src/cmds.rs:3513`：新增单测 `auto_clear_threshold_checks_uncached_input_only`，覆盖等于阈值不清、超阈值清、只读缓存不清、缺投影/缺字段不清。

## 验证
- MSVC 环境按 AGENTS.md 设置 PATH/LIB。
- `cargo +stable-x86_64-pc-windows-msvc test --offline --bin tba`：**237 passed; 0 failed**（新增阈值单测与 ui prefs 单测均通过，耗时 10.06s）。
- 注意：本仓库 Cargo.toml 只有 `[[bin]] name="tba"`，没有 lib target。直接跑要求的
  `cargo +stable-x86_64-pc-windows-msvc test --offline --lib` 报
  `error: no library targets found in package `tba-cli``。此为现有工程结构限制；未为凑 --lib 新增空 lib target。等价的完整单测已用 `--bin tba` 全量通过。

## 产物
- 修改文件：`D:\dev\mcp\src\cmds.rs`、`D:\dev\mcp\src\ui.rs`
- 本报告：`D:\dev\mcp\docs\tba-clear-agent2.md`
