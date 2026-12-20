# tba sub 流程（当前六步）

> 入口块由 `src/ops.rs` 的 `ENTRY_BODY` 生成，版本取 `Cargo.toml`（v0.3.4）。`tba refresh` 只重刷 AGENTS.md 自动块，不启监听。本文只写当前流程。

1. **启动监听**：用户说 `tba sub` → lead 调 `serve_start()`，本轮立即结束，不多说。真正监听是 `tba.exe sub` 常驻进程；`serve_start()` 只把它注册成 `kind:'serve'` / label `tba sub` 的 job。

2. **派活**：lead 先 `tba agent-map`，再 `tba task sub --tag aN --text "<brief>"`（`--title` 可省）。建任务后 CLI POST `/tba-bridge/dispatch`，bridge 用 `subagents.startActivation`（同名 aN 复用则 `sendMessage`）带简报激活子代理；stdout 的 `DISPATCH aN <task_id>` 只是日志回执，不是手工 `subagent()`。bridge `tools/pre-execute` 按 task_id 读 `data/briefs/<task_id>.md`，无 task_id 直接 `DELEGATION_DENY`；`tools/execute` 把简报注入 prompt。

3. **简报与 bridge**：`compactBrief` 只留 `## 任务正文`、非空「已启用 skill」行、10 条能力；Teambition 备注只做报告槽，不当简报源。仓库 `D:\dev\mcp\dsh-tba-bridge\index.js` 由 `src/preset_install.rs` 以 `include_str!` 编进 `tba.exe`，GUI「安装 tba 预设+插件」把它写到 `C:\Users\user\tba\presets\dsh-tba-bridge\index.js` 并 link 进 profile（当前两份 SHA-256 一致：`ee7828854db4d90cb8a33122323be6311b86431f6bff6a1cb17d97242ae58aec`）。改 bridge → 重建 `tba.exe` → 跑一键安装 → **完全重启 DSH**；`tba refresh` 不重载插件。

4. **lead 收口**：lead 只协调、不改文件、不跑非 tba 命令（明显小问题可直接在 lead 修）；`tba` 在 PATH，不搜 exe；对用户只 `tba lead report --text "<一句结论>"`，不转贴正文。`tba ask <aN> -q "..."` 仅用于 choices / irreversible actions / ambiguity。

5. **subagent 回报**：final <120 字符（bridge `FINAL_ANSWER_MAX = 119`），只写结论；不写详情文件/评论，不调 report/done。bridge 在 `turn/end(completed)` 取最后一条 assistant 文本，跑 `tba ask <task_id> --done --text` 写备注+改状态。

6. **构建部署**：MSVC 离线构建，**只部署 `tba.exe`**（`tbagui.exe` 只是 `CREATE_NO_WINDOW` 启动壳，不动）：

```powershell
$env:PATH = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
$env:LIB  = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
Set-Location D:\dev\mcp
cargo +stable-x86_64-pc-windows-msvc build --release --offline
# 先停占用进程，再：
Copy-Item D:\dev\mcp\target\release\tba.exe C:\Users\user\tba\tba.exe -Force
```

之后在 GUI 点「安装 tba 预设+插件」落盘 bridge，再完全重启 DSH。