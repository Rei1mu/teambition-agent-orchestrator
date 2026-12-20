# fix-listener-v2：tba sub 监听文案与抢锁竞态修复

范围：只改代码、版本号与本地构建；未部署、未停进程、未执行 `tba done/close/ask/refresh`。

## 1. 改动清单

1. `dsh-tba-preset/tba-tool-serve.js`
   - `serve_start` 输出 schema `kind.const`：`"background"` → `"serve"`（L155）。
   - `execute` 返回 `kind: "serve"`（L190）。
   - render 文案：`started serve job <id> (tba sub listener)`（L162）。
   - description 去掉自称 background，加入硬互斥指引：`Do not start or manage this listener with job_* or ps run_in_background; use serve_start/serve_list/serve_output/serve_kill.`（L148）。
   - 保持不变：`ctx.jobs.start({ kind: "serve", label: "tba sub" })`；bridge 仍按 `source.kind='tba-tool-serve'` 过滤完成通知。

2. `dsh-tba-preset/cordis.patch.yml`
   - tba / tbaptc 两处 persona suffix（L29、L139）都改为：`Never start or manage the tba sub listener with job_* or ps run_in_background; only serve_start()/serve_list/serve_output/serve_kill. Other non-listener background work still uses job_*.`
   - tbaptc 后缀保留 `Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.`

3. 版本号
   - `dsh-tba-preset/package.json`：`1.1.4` → `1.1.5`。
   - `Cargo.toml` / `Cargo.lock`：`tba-cli 0.2.73` → `0.2.74`。

4. `src/cmds.rs`
   - 新增 `acquire_sub_lock()`：先读 `.pid` / `kill_old_sub_by_pid`，再 `try_lock_path`；失败后做 3 次有界重试（每次 sleep 200ms，重读 `.pid`、再杀旧 sub、再抢锁），仍失败才打印最后一次原始错误并返回。
   - `subagent_watch()` 改为调用该 helper；**抢到锁之后才写 PID**，失败分支不提前写 PID、不删 `.lock`。
   - 新增两条单测：
     - `sub_lock_retry_takes_over_when_pid_written_after_first_attempt`：模拟第二个 sub 首次读到空 PID、抢锁失败，首个 sub 在 200ms 等待中写 PID 并释放锁；断言第二次重读 PID 后接管，且 sleep 顺序为 200ms、300ms。
     - `sub_lock_retry_stops_after_bounded_attempts`：锁始终被占时断言恰好 4 次 kill 检查、3 次 200ms sleep、返回原始错误、且不提前写 PID。

## 2. 验证命令与输出摘要

1. JS 语法 + bridge 过滤：
   ```powershell
   node --check D:/dev/mcp/dsh-tba-preset/tba-tool-serve.js
   node --check D:/dev/mcp/dsh-tba-bridge/index.js
   node --check D:/dev/mcp/.archive-tmp/verify-serve-filter.mjs
   node D:/dev/mcp/.archive-tmp/verify-serve-filter.mjs
   ```
   结果：exit 0；输出 `PASS: tba sub tool-jobs notice silenced; normal completion delivered`。
   `.archive-tmp/verify-serve-filter.mjs` 仍适用：它验证的是 `source.kind='tba-tool-serve'` 与 `source.kind='tool-jobs'` 的通知过滤，不依赖 `serve_start` 输出 `kind`；新 `kind='serve'` 不改变过滤条件，故未改断言。

2. Rust 测试（MSVC）：
   ```powershell
   $env:PATH = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
   $env:LIB  = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
   cargo +stable-x86_64-pc-windows-msvc test --offline
   ```
   结果：exit 0；`234 passed; 0 failed`；两条新增 `cmds::tests::sub_lock_retry_*` 均 ok。中途曾因 `unwrap_err` 需要 `Debug` / sleep 闭包约束写成 `Fn` 报错，已改为 `match` 取错与 `FnMut`，最终全绿。

3. Rust 发布构建（MSVC）：
   ```powershell
   cargo +stable-x86_64-pc-windows-msvc build --release --offline
   ```
   结果：exit 0；`Finished release profile [optimized] target(s)`。仅有一条既存无关警告 `field 'paths' is never read`（`src/ui.rs:172`），未改动。

## 3. 需要 lead 部署与重启

- 本次没有部署、没有停进程。lead 替换 CLI 前先确认运行中的 `tba` 进程是否占用文件；按项目惯例复制：
  ```powershell
  Copy-Item D:\dev\mcp\target\release\tba.exe   C:\Users\user\tba\tba.exe   -Force
  Copy-Item D:\dev\mcp\target\release\tbagui.exe C:\Users\user\tba\tbagui.exe -Force
  ```
  不要误停无关的 `tba.exe serve` 回复聚合器；是否停旧监听由 lead 按现场进程判断。

- 将 `@local/dsh-tba-preset` v1.1.5 安装/刷新到 DSH profile，并**重启 DSH**，让 persona suffix 与 `serve_start` 的 schema/render/description 生效。bridge 过滤逻辑未改，无需因本修复单独重部署 bridge（除非 bundle 打包流程统一重发）。

- 重启后验收：`serve_start()` 返回 `kind: "serve"`，对话显示 `started serve job <id> (tba sub listener)`；`serve_list` 显示 `[serve] tba sub` 且 running；监听器只用 `serve_list/serve_output/serve_kill` 管理，不再用 `job_*` 或 `ps run_in_background`。

REPORT=D:\dev\mcp\.archive-tmp\fix-listener-v2.md; claim=clm-18ea4329195b4220-0; status=ok
