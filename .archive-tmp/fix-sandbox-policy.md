# Fix sandboxPolicy for tba serve tool

## 结论
已按要求保留 shell service 封装，仅给 `serve_start` 的 `ctx.shell.resolve` 注入会话级 sandboxPolicy；版本已 bump、离线构建与单测通过、新二进制已部署，`tba refresh` 后 AGENTS.md 标记更新为 v0.2.75。

## 改动
- `dsh-tba-preset/tba-tool-serve.js`
  - `inject`: 增加 `"sandboxPolicy"`。
  - `apply(ctx)`: 增加 `const sandboxPolicy = ctx.get("sandboxPolicy")`。
  - `serve_start.execute`: 按 pwsh-lite 写法解析 `policy = sandboxPolicy?.resolve(exec.agent === undefined ? {} : { session: exec.agent.session })`，再传给 `ctx.shell.resolve({ command: COMMAND, workdir: cwd, onExpiry: "none", ...policy !== undefined ? { sandboxPolicy: policy } : {} })`。
  - kind / label / source.kind / bridge 过滤未改。
- `dsh-tba-preset/package.json`: 1.1.5 -> 1.1.6。
- `Cargo.toml` / `Cargo.lock`: tba-cli 0.2.74 -> 0.2.75。
- `AGENTS.md`: 由新 exe 的 `tba refresh` 更新为 `v0.2.75`。

## 验证
- `node --check dsh-tba-preset/tba-tool-serve.js`: exit 0。
- MSVC 环境 `cargo +stable-x86_64-pc-windows-msvc test --offline`: 234 passed; 0 failed; 0 ignored。
- MSVC 环境 `cargo +stable-x86_64-pc-windows-msvc build --release --offline`: exit 0；仅有既有 warning `field `paths` is never read` (src/ui.rs:172)。
- 部署前检查 CommandLine 严格等于 `C:\Users\user\tba\tba.exe serve` 的进程：PID 86496；`Stop-Process -Id 86496`（未加 -Force、未加其他过滤）；复查剩余 0。
- 部署后 SHA-256：
  - tba.exe: `D:\dev\mcp\target\release\tba.exe` 与 `C:\Users\user\tba\tba.exe` 同为 `BC19299FC10EB1DDB83A4E650F6227E21F8CB7FB51DE8F6A268829AC7A6F1724`。
  - tbagui.exe: `D:\dev\mcp\target\release\tbagui.exe` 与 `C:\Users\user\tba\tbagui.exe` 同为 `803175FF57AE532442485E1FB165D0D07A69041C459DC938541D473B4D05BCF8`。
- `C:\Users\user\tba\tba.exe refresh`（在 D:\dev\mcp，不带 -f）：exit 0；`AGENTS.md` 第 1 行 `<!-- tba:begin v0.2.75 -->`，第 52 行 `<!-- tba:end v0.2.75 -->`。

## 备注
- 未调用 `tools.serve_start`；最终监听实测留给 lead。
- 未运行 `tba done/close/ask`，未重启 DSH，未动其他进程。
- git diff 显示工作区基线中 Cargo.toml 为 0.2.68、preset package.json 为 1.1.1、`dsh-tba-preset/tba-tool-serve.js` 为未跟踪文件；本任务严格按用户给定的当前版本 0.2.74 / 1.1.5 bump 到 0.2.75 / 1.1.6。

REPORT=D:\dev\mcp\.archive-tmp\fix-sandbox-policy.md; claim=clm-18ea4329195b4220-0; status=ok