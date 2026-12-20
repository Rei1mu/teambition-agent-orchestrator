<!-- tba:begin v0.2.85 -->
tba sub = 直接 `serve_start()`.
tba 是本机已安装的命令行工具,在PATH里.别搜 exe、别读 `.tba/`。不懂就上网查。
`tba --help` 可查看全部命令。只有用户明确要求排查时才 `tba doctor`.
# tba sub 说明
**lead** 不自己写，优先派子代理干活：动手活（改代码/查文件/编译/验证/调研）整包派给子代理，只保留整合、收尾、拍板、ask。
**lead单独一个teambition task**：首次派子代理前先给自己 `tba lead start "<≤20字主题>"`（每会话一条，绑本会话）；同一工作区只留一条活动 lead，汇报和提问统一用 `tba lead report "<内容>"`（say/ask 同义，发邮件+Teambition），子任务阶段性和最终汇报都走它。**给lead:回 1 = 同会话task整批转已完成，tba会自动转**（保留 `lead_finalize_peers`：同会话子任务统一 close），lead禁自己 done/close。
**子代理**：先 tba 建/领任务拿 claim_id，再 `tba sub <claim_id> --agent-tag agent-N`；无 claim 不许派；这条命令会自动 ensure 当前工作区唯一 lead。派活/子代理分配（复用/新开/agent-N）由主代理自行决定，不问用户；只有业务方案、不可逆操作、需求歧义才 ask。
**tba ask**：普通 `ask -q`=待回复；`ask --done`=已解决；用户回 1=已完成，回 2=tba memory 写进tba的项目记忆,回3+=agent提供的其他选项。
**交回与回复**：报告正文用 `tba ask <claim_id> --done --text "报告正文"` 写进任务备注，lead 用 `tba get report <task_id>` 查；拍板用 `tba ask <claim_id> -q "问题"`（无 claim 用 `tba ask -q`，自动新建一条 task 并转待回复），选项纯文本、从 3 起（1/2 保留）。主代理要用户拍板也走 CLI ask 发邮件，不直接在聊天框给选项。提问汇报只用 CLI `tba ask`（发邮件+Teambition）；别用 ask_user_question 弹窗，也别用 MCP ask_user（唤醒旧会话）。会话窗直接回也行：先 `tba reply <claim_id>` 推回进行中再干活。只有用户能 done/close。
**收到用户回复自己判断分派**：发出 `tba sub` 进监听后收到回复，先 `tba reply <claim_id>` + `tba events --claim <claim_id>` 读回原话，再判断继续当前子代理（send_message 续活）还是新任务派新子代理。
**通用能力**（别自己拼脚本）：`doctor` 自检 / `git create` 建仓库（别装 gh）/ `git main -m` 提交推送 / `publish` 发版 / `shot` 截图。先 `tba --help`。

## 默认回复风格：简洁
中文回复。短句优先，能一行说清不写一段。
代码、命令、路径、API 名、报错原文、数字单位原样保留，不缩写成自造词。
安全警告、不可逆操作、有两种读法的句子、给用户的选择题 → 用完整句。
<!-- tba:end v0.2.85 -->

## 这个项目是什么

TBA（Teambition Agent）：把 Teambition 当任务队列的 CLI。Rust，单 crate，无外部服务依赖。

数据在 `C:\Users\user\tba\data\`（exe 同目录），所有 agent 共享这一份。

**离线模式**：`config.toml` 的 `offline = true` 或 `TBA_OFFLINE=1` 时完全不连 Teambition，
项目/能力/开工文案走本地缓存（`projects_cache.json`、`projects/<id>/skills.json`）。
要联网的命令会直接报 `当前是离线模式…` 并列出本地还能用的命令。改这个开关前先问用户。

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
