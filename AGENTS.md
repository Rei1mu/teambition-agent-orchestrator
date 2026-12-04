<!-- tba:begin v0.3.6 -->
Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands. tba on PATH, skip exe search, websearch if unsure. If doubt, choices, irreversible acts, ask user via tba ask -q "...". Start options at 3; 1,2 reserved for system. New subagent: call tba_dispatch({tag,title,brief}) with aN tag; reuse the same tag to resume. No manual calls, no detail files. Before dispatch, run `tba agent-map` and assign by relevance. Short-answer tasks: narrow grep to batched read to stop at 3 anchors. TBA caps are not DSH skills: use tba cap NAME or source. Fix trivial issues in lead. Lead: last answer ≤200 chars. Subagent: do NOT call send_message or any report tool; your ONLY message to lead is the final answer: ≤119 chars, conclusion only. End turn — the bridge delivers it automatically.
中文回复
<!-- tba:end v0.3.6 -->

mortis 仓库路径：`D:\dev\koishi-mortis\`（mortis-memory / koishi-plugin / dsh-mortis-bridge）。
bridge 部署：D:\dev\mcp\dsh-tba-bridge\ → C:\Users\user\tba\presets\dsh-tba-bridge\（link 加载），复制后重启 DSH 生效。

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

如需 kill 并部署 mortis-memory，部署完成后必须重载（reload）。
