# agent-2 执行报告：移除 serve_list / serve_output / serve_kill

claim_id: clm-18ea8cebb39b79d4-0
项目: tba-cli (D:\dev\mcp)，v0.2.84
依据: 用户拍板方案（lead 转派）；未改 bridge、未改 AGENTS.md、未改 tests/docs/旧报告。

---

## 1. 改了哪些文件/行

**A. `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml`**
- L29（tba 模式 persona `config.suffix`）：整句替换为 `suffix: 'tba sub listener: serve_start();'`。原 manage with serve_list/serve_output/serve_kill、Never start job_* 等后半句全删。
- L142（tbaptc 模式）：替换为 `suffix: 'tba sub listener: serve_start(); Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.'`。PTC 那句按要求保留并放在新句之后。
- 两处最终文本（原样）：
  - L29: `suffix: 'tba sub listener: serve_start();'`
  - L142: `suffix: 'tba sub listener: serve_start(); Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.'`

**B. `D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js`**
- 只保留 `serve_start` 工具注册（现 `description: "Start (or reuse) the tba sub listener."`，不再提任何 serve_* 或 job_*/ps）。
- 删除 `serve_list`、`serve_output`、`serve_kill` 的 `ctx.tools.register(defineTool(...))` 整块（原 L249-348）。
- 随之清理的死代码：
  - import 去掉 `ToolArgsError`；常量 `LABEL`、`JOB_SCHEMA` 删除。
  - 函数 `validateJobId`、`publicJob`、`statusLine`、`requestStop`、`getListener`、`readDelta` 删除。
  - `settle()` 去掉 `rec.resolveSettled?.()`；`serve_start` 的 rec 去掉只供 `serve_output` 用的 `settled/resolveSettled/cursor/spills` 字段与 Promise 构造。
  - `presentJobCall(title, kind, rawInput)` 简化为 `presentJobCall(title, kind)`（rawInput 只被被删工具使用）。
  - 头部注释 `model-facing controls` → `model-facing control`；删掉「Shared by serve_kill and the Web header stop button」注释。
  - 保留：方案 B 不进 ctx.jobs、`Symbol.for("dsh-tba-bridge.serve-listeners.v1")` 全局 registry、`TBA_DSH_HOST_PID` 标记、复用同 cwd 监听、sandboxPolicy 传递、插件 dispose 清理。
- 改后文件 154 行；用 Electron runtime `node --check` 语法检查通过（EXIT 0）。

**C. `D:\dev\mcp\dsh-tba-preset\package.json`**
- `"version": "1.1.14"` → `"version": "1.1.15"`（patch 递增，让 preset_install.rs 版本门生效）。

未改：bridge (`dsh-tba-bridge/index.js`)、AGENTS.md、tests、docs、旧报告。

## 2. 编译与验证

MSVC 环境（PATH/LIB 按 AGENTS.md 设置），工具链 `+stable-x86_64-pc-windows-msvc`：
- `cargo test --offline --lib`：报 `no library targets found in package `tba-cli``（无 lib target，改用全量 test）。
- `cargo test --offline` 最后几行：
  - `test result: ok. 237 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.07s`
  - `     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-7348ff2168721391.exe)`
  - `running 0 tests`
  - `test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s`
  - `EXITCODE=0`
- `cargo build --release --offline` 最后几行：
  - `    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis`
  - `    = note: `#[warn(dead_code)]` (part of `#[warn(unused)]`) on by default`
  - `warning: `tba-cli` (bin "tba") generated 1 warning`
  - `    Finished `release` profile [optimized] target(s) in 15.74s`
  - `EXITCODE=0`
- 该 warning 是既有 dead_code 提示，与本次改动无关。
- JS 语法检查：`node --check D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js` EXIT 0。

## 3. 部署与生效状态

- 部署：先 `serve_kill` 停掉运行中的 `tba sub` 监听（PID 62408，`"C:\Users\user\tba\tba.exe" sub`），否则文件被占用；然后：
  - `Copy-Item D:\dev\mcp\target\release\tba.exe C:\Users\user\tba\tba.exe -Force` → OK
  - `Copy-Item D:\dev\mcp\target\release\tbagui.exe C:\Users\user\tba\tbagui.exe -Force` → OK
  - SHA-256 两边一致：`3EA47DEC9BDAE2F411FD9DF1EDD526AEF50861DF1E0CF9E55A64A0C986F9E527`。
- 监听已用 `serve_start()` 重新挂上：`serve-mwsobeay-2 [serve] running`（cwd D:\dev\mcp）。旧 `serve-mwsm34t1-1` 为 `killed`。
- `tba refresh` 已跑，输出 `AGENTS.md 无需改动`；**它只重建 AGENTS.md，不写 preset**。核对发现 profile 的 `@local\dsh-tba-preset` 是指向 `D:\dev\mcp\dsh-tba-preset` 的 Junction（`LinkType=Junction`），所以源码改动已直接是 profile 副本：profile 侧读到 version 1.1.15、两句新 suffix、`tba-tool-serve.js` 只剩 `description: "Start (or reuse) the tba sub listener."` 且无 serve_list/output/kill。
- **当前 DSH 进程仍是旧 preset 修订，三个工具在本次会话的工具表里还在。需用户手动完全退出并重启 DSH、新建会话后才真正移除；按 lead 要求未重启 DSH。**

## 4. 未改的失效引用（只报告）

按 lead 要求，grep 了源码/tests/docs/AGENTS.md，以下引用因工具删除而过时，均未改：
- `src\caps.rs:450`：`BODY_DSH_LISTENER` 红线 2 仍写「启停监听只用 serve_start/serve_list/serve_output/serve_kill」。这是 `tba cap dsh-listener` 的正文（用到才读的能力说明），会提到已不存在的三个工具。未改（指令限定只改两处源码 + package.json）。
- `AGENTS.md`：全文 57 行已核对，**没有** serve_list/serve_output/serve_kill 引用（只有 `tba sub = 直接 serve_start()`），无需改。
- tests：全量 `cargo test` 237 passed，没有测试直接引用被删工具名；`src\caps.rs` 的测试只断言正文含 `serve` 关键字，不受影响。
- 历史文档/报告（描述当时的实现，未改）：
  - `docs\dsh-exit-listener-cleanup-report.md:9`（serve_kill 的 kill 路径）
  - `docs\serve-decouple-jobs-registry-report.md:13,21,33`（serve_output 游标 / 三工具 / UI 查看）
  - `docs\serve-listener-count-ui-report.md:10,19,20`（serve_list.execute / serve_kill.execute）
  - `docs\serve-listener-route-registration-report.md:22,69,73`（serve_* 行为不变 / 复验步骤）
  - `docs\shadow-debug.md:3,53`（多一次 serve_output(wait:true)）
  - `docs\serve-wake-filter-fix-report.md:29`、`docs\serve-wake-quick-filter-fix-report.md:30`（复验用 serve_kill）
  - `自审.md:14,22,26,27`（历史执行复盘）
  - `report-agent-2-serve-prompt-kill.md`（上一份调研报告，记录改前原文与行号）
- 这些文件均为历史记录/说明，不影响运行；按指令不改。

## 5. 剩余风险（用户已知悉，未改）

- bridge 的 `GET /tba-serve/listeners`（`index.js:494-501`）和 `POST /tba-serve/kill`（L503-526）仍开放，且**无 token、无 loopback、无 owner 校验**（对比 wake L411-419、clear L468-477 都有）。Web 顶部监听停止按钮仍依赖它们；本机任意进程可 POST 停掉任意 serve 监听。用户拍板保留。
- `guardTbaToolServeCompletion`（bridge index.js L275-306、L340-350）仍按 `source.kind === 'tba-tool-serve'` / summary 以 serve 开头过滤 completion notice；删工具后不再有来自这三个工具的 completion，该过滤实际变惰性，但保留无害。
- CLI 侧 `data/sub/*.lock` + `.pid` 抢占仍会杀同工作区旧监听（`src\cmds.rs:399-428,513-539,1418-1440`）；用户认可，不加 owner 护栏。
- persona suffix 现在是纯正向一句，去掉了「别用 job_*/ps 起监听」的常驻提醒；仅剩 AGENTS.md 入口和用到才读的 `tba cap dsh-listener`（其正文仍提已删工具名）作为兜底。
- 本次未提交（未跑 `tba git main`）；需用户重启 DSH 后做真实验收。
