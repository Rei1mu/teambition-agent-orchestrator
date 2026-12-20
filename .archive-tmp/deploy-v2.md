# deploy-v2 部署报告

- 工作区：`D:\dev\mcp`
- 构建产物：`D:\dev\mcp\target\release\tba.exe`、`D:\dev\mcp\target\release\tbagui.exe`

## 1. 停进程与复制

- 初始只发现一条严格匹配 `C:\Users\user\tba\tba.exe serve` 的进程：PID 74084。用 `Stop-Process -Id 74084`（无 `-Force`）停止。
- DSH 自动重拉严格匹配的 serve；依次又停 PID 15480、PID 5908。每次都只匹配 `CommandLine -ceq 'C:\Users\user\tba\tba.exe serve'`，未动其他进程。
- 停 PID 5908 的同一次命令内立即 `Copy-Item ... -Force` 成功；未再遇到文件占用。
- 最终复制与 SHA-256：
  - `tba.exe`：`A85E9315A74A720BDDC146E6472E74F64F6371AD025562A9179B980617FEB4DF`，源/目标一致。
  - `tbagui.exe`：`BE91BEC5082B2FF08D1814D981FC1DF111376ECDC36DE3E6287AA764F5F888A6`，源/目标一致。
- 异常与纠正：首条复制脚本里 `$dstB` 误写成 `C:\Users\user\tba\bagui.exe`（多写了一次赋值），随后立即按正确目标 `C:\Users\user\tba\tbagui.exe` 重新复制并校验。最终检查 `STRAY_BAGUI_EXISTS=False`，目录下无 `bagui.exe`；`tbagui.exe` 哈希正确。
- 当前 serve 进程：PID 86496，命令行严格为 `C:\Users\user\tba\tba.exe serve`，是 DSH 自动重拉，未由本代理调用 `serve_start()`，未重启 DSH。

## 2. 内嵌资源与版本输出

对部署后的 `C:\Users\user\tba\tba.exe` 读取字节并按 Latin-1 / UTF-8 解码检索：

- `tba-tool-serve.js` = True
- `1.1.5` = True
- `0.1.1` = True
- `serve_start()` = True
- `started serve job` = True
- `tba sub listener` = True
- `Do not start or manage this listener` = True
- `job_* or ps run_in_background` = True
- Rust release 不含 `acquire_sub_lock` 函数名（符号被裁掉）；新抢锁文案确认存在：`已停掉同工作区的旧监听` = True、`tba sub 监听` = True、`本工作区已有监听且无法接管` = True、`要重挂先停掉旧的` = True。

CLI 输出：

- `& 'C:\Users\user\tba\tba.exe' --version` → `tba 0.2.74`，exit 0。
- `& 'C:\Users\user\tba\tba.exe' --help` → exit 0，含 `-V, --version  Print version`。

## 3. AGENTS.md 刷新

- 刷新前首行：`<!-- tba:begin v0.2.73 -->`。
- 在 `D:\dev\mcp` 用新 exe 执行 `& 'C:\Users\user\tba\tba.exe' refresh`（不带 `-f`）。
- 输出：`已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`，exit 0。
- 刷新后首行：`<!-- tba:begin v0.2.74 -->`。无需 `-f`。

## 4. 过期监听状态

- `C:\Users\user\tba\data\sub\3940a90a946a-mcp.pid` 不存在，按要求跳过删除。
- 同目录 `.lock` 存在，未删除、未改动。
- 当前只有 `tba.exe serve`，没有 `tba.exe sub` 进程；未动 serve。

## 5. 未执行项

- 未调用 `tools.serve_start`。
- 未重启 DSH。
- 未运行 `tba done` / `tba close` / `tba ask`。

REPORT=D:\dev\mcp\.archive-tmp\deploy-v2.md; claim=clm-18ea4329195b4220-0; status=ok