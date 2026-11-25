# serve 脱离 ctx.jobs registry 报告（agent-1 / clm-18ea8094c0c77a1c-0）

## 结论

按用户拍板的**方案 B** 完成：`tba sub` 常驻监听不再注册进 DSH 的 `ctx.jobs`。
监听进程改由 `tba-tool-serve.js` 自己的插件级 registry 管理，DSH 的 `@deepseek-ai/dsh-tool-jobs` 再也看不到它的 settlement，因此**不会因 kill / 退出触发 completion notice → owner.followup() 唤醒旧会话**；同一工作区的新会话调用 `serve_start()` 会**复用仍在跑的监听**，不再起第二个 `tba sub` 去抢 CLI 锁并杀掉旧会话的进程。

## 依据（读过的源码）

- `dsh-tool-jobs/src/index.ts:370-430`：任何 `ctx.jobs` job 结算（非 teardown）都会造 notice 并 `owner.followup()/inject()`；`source.kind='tool-jobs'`。脱离 registry 后这条链彻底不存在。
- `dsh-jobs-local/src/index.ts:655-671`：owner disposal 会 cancel 它名下的 job，旧 job 结算带来额外唤醒路径。
- `src/cmds.rs:399-469, 1341-1360`：裸 `tba sub` 按 `.pid` 抢锁，同 key（工作区哈希 + agent）的新进程会 `Stop-Process`（`kill_old_sub_by_pid`）。新会话不再 spawn 第二个监听，就从源头避免了这次 kill。
- `dsh-shell/src/types.ts:188-220`：`ShellProcess.observed.std{out,err}.readFrom(offset)` 提供独立游标，用它实现 `serve_output` 的逐次读取，不依赖 `ctx.jobs.read`。

## 改动

### dsh-tba-preset/tba-tool-serve.js（重写，唯一功能改动）
- `inject`：去掉 `"jobs"`，只留 `tools/shell/workingDirectory/sandboxPolicy`。
- 新增插件级 `listeners: Map` + `nextId()` / `isLive(rec)` / `getListener(id)` / `settle(rec,outcome)` / `readDelta(rec)`，自己管状态、游标、输出和 promise。
- `serve_start`（改动函数）：先在 registry 里找**同 cwd 且仍 live** 的监听并直接返回其 id；没有才 `ctx.shell.resolve/execute`。仍传会话 `sandboxPolicy.resolve()`（Windows 写 `data/sub/*.lock` 必须）。`ctx.effect` 注册插件卸载时清理进程。
- `serve_list` / `serve_output` / `serve_kill`（改动函数）：全部读写自己的 registry；`serve_output` 用每 listener 的 stdout/stderr 字节游标，`wait` 用每记录 `settled` promise + 超时/abort 清理；`serve_kill` 只 abort controller + `proc.kill()`，不碰 `ctx.jobs.kill`。
- 删除原 `processSources/processJob/renderRead` 与 `ctx.jobs.events.subscribe` / `killedByModel` / `serveJobs` 授权表（无 registry 即无需授权 / notice 抑制）。
- 工具名、参数与输出 JSON schema 不变，模型侧 `serve_start/list/output/kill` 用法不变（描述文字同步为「复用/列出本 DSH 进程的监听」）。

### dsh-tba-preset/package.json
- version `1.1.11` → `1.1.12`，触发 GUI 预设升级写盘（否则版本门判「已是最新」跳过）。

### tests/serve-decoupled.test.mjs（新增）
- 用临时 `@deepseek-ai/dsh-tools` stub 直接 import 插件，fake ctx **故意没有 `jobs`**，断言：inject 不含 jobs、A 会话启动一次进程并传 sandboxPolicy、B 会话复用同一 id 且进程数不变、输出游标不重放、kill 只杀自己的进程且无 `ctx.jobs` 调用、旧监听终止后下一次 start 重新拉起。

### 未改动（有意保留）
- `dsh-tba-bridge/index.js`：原有 serve completion notice 过滤变成空闲兜底（不再有 serve job 通知），不动以免影响其他唤醒路径。
- `dsh-tba-preset/client.js`：顶部 job-list 只显示 `ctx.jobs` 里的普通任务，「listeners」分组会空；监听改由 `serve_list` 工具查看。UI 不是本任务必需改动，且项目记忆规定 UI 由用户自行验收。
- `src/cmds.rs`：CLI 抢锁仍在，但新会话不再触发它；未改 Rust，未新增/部署 exe。

## 验证

1. `node --check dsh-tba-preset/tba-tool-serve.js` → SYNTAX_OK。
2. `node tests/serve-decoupled.test.mjs` → `SERVE_DECOUPLED_OK calls=2 sandbox=2`（exit 0）。
3. `node tests/bridge-dispatch.test.mjs` → `bridge dispatch tests passed`（exit 0）。
4. MSVC 离线单测（`cargo +stable-x86_64-pc-windows-msvc test --offline --quiet`）最后 5 行：
   ```
   running 236 tests
   .......... 174/236
   ..............................................................
   test result: ok. 236 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s
   test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
   ```
5. MSVC release 构建最后 4 行：
   ```
   warning: field `paths` is never read
   warning: `tba-cli` (bin "tba") generated 1 warning
   Finished `release` profile [optimized] target(s) in 15.46s
   ```（exit 0；唯一 warning 是既存 `src/ui.rs:181` dead_code，与本次改动无关）
6. 静态复核：插件全文无 `ctx.jobs.start` / `jobs.events.subscribe`，`inject` 不含 `jobs`；`preset_install.rs` 的内嵌断言 `const name = "tba-tool-serve"` 仍成立。
7. 说明：`tests/bridge-killed-notice.test.mjs` 仍失败，属**改动前已存在**的陈旧断言（期望 bridge 按 label 文本匹配，当前 bridge 已按 job kind 匹配并加 `prepend:true`），与本次改动无关，未顺手改它。

## 交付 / 后续

- 源码：`dsh-tba-preset/tba-tool-serve.js`、`dsh-tba-preset/package.json`、`tests/serve-decoupled.test.mjs`。
- release exe 已编译（`target/release/tba.exe`，内嵌 1.1.12 预设），**未部署**；部署与是否重启 DSH 由 lead / 用户决定。
- 运行中的 DSH 仍加载旧插件：需重载 `dsh-tba-preset` 或重启 DSH 才生效。profile 的预设是 `link:D:/dev/mcp/dsh-tba-preset`，重载后直接读源码，无需拷贝；`C:\Users\user\tba\presets\dsh-tba-preset` 那份是旧 GUI 副本（1.0.4），下次 GUI 安装按 version 门自动升级。
