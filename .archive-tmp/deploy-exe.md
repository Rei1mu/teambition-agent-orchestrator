# tba.exe 部署报告

- claim: clm-18ea4329195b4220-0
- 工作区: D:\dev\mcp
- 时间: 2026-11-23（本地时区 Asia/Shanghai）

## 1. 停掉占用 tba.exe 的进程

命令：

```powershell
Get-CimInstance Win32_Process -Filter "ProcessId=11352" | Select-Object ProcessId,Name,CommandLine,ExecutablePath | Format-List
```

确认结果：PID 11352，Name=tba.exe，CommandLine=`C:\Users\user\tba\tba.exe serve`，ExecutablePath=`C:\Users\user\tba\tba.exe`，与授权目标一致。

命令：

```powershell
Stop-Process -Id 11352
```

未使用 `-Force`，未停止其他无关进程。

随后做独占打开检查时发现文件仍被占用：DSH 自动重新拉起了同命令行的 `tba.exe serve`，依次出现 PID 58724、55916、66320、72292。用同样的精确条件（Name=tba.exe、ExecutablePath=C:\Users\user\tba\tba.exe、CommandLine 严格等于 `C:\Users\user\tba\tba.exe serve`）逐个 `Stop-Process -Id <pid>`，未强杀其他进程。最后一轮停止后，Copy-Item 成功，文件已释放可覆盖。

## 2. 覆盖复制

第一次脚本里源路径误写成 `D:\dev\mcp\target\release\bagui.exe`，该文件不存在；tba.exe 的复制已执行，但 tbagui.exe 复制失败。随即用正确源路径重跑：

```powershell
Copy-Item D:\dev\mcp\target\release\tba.exe   C:\Users\user\tba\tba.exe   -Force
Copy-Item D:\dev\mcp\target\release\tbagui.exe C:\Users\user\tba\bagui.exe -Force
```

结果：copy success，剩余 tba serve 进程输出为空。

## 3. 哈希与内嵌文案验证

命令：

```powershell
Get-FileHash -LiteralPath D:\dev\mcp\target\release\tba.exe,C:\Users\user\tba\tba.exe,D:\dev\mcp\target\release\tbagui.exe,C:\Users\user\tba\bagui.exe -Algorithm SHA256
```

| 文件 | SHA-256 |
| --- | --- |
| D:\dev\mcp\target\release\tba.exe | 44B49D1B11420AB2D119872B904D990DF7F0218F53D1A4FA846A7A0E5CA3D654 |
| C:\Users\user\tba\tba.exe | 44B49D1B11420AB2D119872B904D990DF7F0218F53D1A4FA846A7A0E5CA3D654 |
| D:\dev\mcp\target\release\tbagui.exe | C13BCA4080A7C69B392F72DDFDF84448C3D1E58D723341BDD84C9DF2C6EBF0DE |
| C:\Users\user\tba\bagui.exe | C13BCA4080A7C69B392F72DDFDF84448C3D1E58D723341BDD84C9DF2C6EBF0DE |

结论：两个部署文件与构建产物逐字节一致。

用 .NET 读取 `C:\Users\user\tba\tba.exe` 字节并按 Latin-1 / UTF-8 双解码做 Contains 检查：

| 内嵌串 | Latin-1 | UTF-8 |
| --- | --- | --- |
| tba-tool-serve.js | True | True |
| "version": "1.1.4" | True | True |
| "version": "0.1.1" | True | True |
| serve_start() | True | True |
| 常驻监听必须用 | False | True |
| "run_in_background": true | False | False |
| run_in_background: true | False | False |

结论：新文案与版本号均已内嵌；旧的 `"run_in_background": true` / `run_in_background: true` 内嵌文案 MISSING。（通用词 `run_in_background` 仍存在于工具 schema 名，属正常。）

## 4. AGENTS.md 自动刷新

刷新前标记：`<!-- tba:begin v0.2.72 -->`。

命令（工作目录 D:\dev\mcp，直接调用新部署的 exe，不带 -f）：

```powershell
& 'C:\Users\user\tba\tba.exe' refresh
```

输出：`已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`，EXIT=0。

读回验证：

- 第 1 行为 `<!-- tba:begin v0.2.73 -->`，第 52 行为 `<!-- tba:end v0.2.73 -->`。
- 第 26 行为新文案：`**`tba sub` 常驻监听必须用 `serve_start()``...不许用 `run_in_background` 或普通 `job_*` 启动监听...`。
- 全文未出现旧的 `run_in_background: true` 启动监听文案。
- 版本标记已按 0.2.73 重写，未使用 `refresh -f`，无需重试。

## 5. 未做事项 / 用户后续

- 未重启 DSH（会杀掉当前会话）。
- 未执行 `tba done` / `tba close` / `tba ask`。
- 未改其他源码。

需用户手动：完全退出并重新启动 DSH，使其按新 `C:\Users\user\tba\tba.exe` 重新加载 MCP server / 工具定义。重启后可选验证 MCP server 从新 exe 启动、AGENTS 自动块仍为 v0.2.73。

## 6. 事后纠正

第 2 节复制目标笔误：报告写成 `C:\Users\user\tba\bagui.exe`，实际应部署 `C:\Users\user\tba\tbagui.exe`。已补做：新 `tbagui.exe` 覆盖完成，SHA-256 与构建产物同为 `C13BCA4080A7C69B392F72DDFDF84448C3D1E58D723341BDD84C9DF2C6EBF0DE`；误建的 `C:\Users\user\tba\bagui.exe` 已删除。任务备注已同步。

REPORT=D:\dev\mcp\.archive-tmp\deploy-exe.md; claim=clm-18ea4329195b4220-0; status=ok
