<!-- tba:begin v0.3.4 -->
If tba sub = call serve_start(), end turn. Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands. tba on PATH, skip exe search, websearch if unsure. If doubt, choices, irreversible acts, ask user via tba ask -q "...". Start options at 3; 1,2 reserved for system. New subagent: tba task sub --text "brief" (no --tag; tba assigns aN; --tag aN only to resume). No manual calls, no detail files. Run tba agent-map pre-dispatch, assign by relevance. Fix trivial issues in lead. Report: tba lead report --text "one-sentence conclusion" Subagent: Final answer <120 chars, conclusion only, send to lead.
中文回复
<!-- tba:end v0.3.4 -->

修改 AGENTS.md generator 的任何文案前，必须先把拟改动文案提交给用户审核，得到明确同意后才能改。

## 这个项目是什么

TBA（Teambition Agent）：把 Teambition 当任务队列的 CLI。Rust，单 crate，无外部服务依赖。

数据在 `C:\Users\user\tba\data\`（exe 同目录），所有 agent 共享这一份。

## 编译与部署

**必须用 MSVC 环境**。Git Bash 直接 `cargo build` 会命中 PortableGit 的 GNU `link.exe` 而失败。

```powershell
$env:PATH = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
$env:LIB  = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
Set-Location D:\dev\mcp
cargo +stable-x86_64-pc-windows-msvc build --release --offline
```

部署。**没有目录联接，不覆盖就不生效**。替换前先关掉运行中的 `tba` 进程，否则文件被占用：

```powershell
Copy-Item D:\dev\mcp\target\release\tba.exe  C:\Users\user\tba\tba.exe  -Force
Copy-Item D:\dev\mcp\target\release\tbagui.exe C:\Users\user\tba\tbagui.exe -Force
```

`tbagui.exe` 是双击入口（GUI 子系统，`src/bin/tbagui.rs`）：用 `CREATE_NO_WINDOW` 拉起
`tba.exe ui`，所以快捷方式启动不会闪黑框。`tba.exe` 保持 console 子系统（CLI 要 stdout）。
两个都要部署：只换 `tba.exe` 时窗口照样能开（启动器只是个壳），但启动器本身的改动不会生效。

单测：同一条命令把 `build --release` 换成 `test`。

## 详细流程

看 `docs/流程图.md`。需要时再读，不要一开始就整份加载。
