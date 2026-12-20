# fix-serve：tba sub 结算唤醒与 GUI 一键安装旧 bundle 修复报告

## 改动清单

1. `dsh-tba-preset/tba-tool-serve.js`
   - `serve_start` 启动的 `kind: "serve"` job 改为带 `owner: exec.agent.id`，不再依赖 global job controller；job kind 仍是 `"serve"`。
   - 删除插件自己发的 `tba-tool-serve` completion notice 及 `owners: "all"` settled 订阅；只保留 `removed` 事件清理 `serveJobs` / `killedByModel`。结算通知交给 preset scope 里的 `@deepseek-ai/dsh-tool-jobs`。
   - 保留 `dsh-tool-jobs` 插件挂载，未改 persona/patch 文案。

2. `dsh-tba-bridge/index.js`（并已同步到当前 profile link 目标）
   - 同一个 `isTbaToolServeCompletionNotice()` 现在同时拦截：
     - 旧 `source.kind === 'tba-tool-serve' && source.form === 'notice'`，
     - 新 owned serve job 的 tool-jobs notice：`source.kind === 'tool-jobs'`、`form === 'notice'`、`source.summary` 精确匹配 `/^serve tba sub \[status:/`（由 `completionSummary` 的 kind + label + statusLine 生成）。
   - 普通 background job completion（包括其他 label 的 `tool-jobs` notice）仍照常 `send/followup/steer/inject`；`agent/inbox/inserted` 兜底也只摘掉可确认的 tba sub notice。

3. `dsh-tba-bridge/package.json`
   - version `0.1.0` → `0.1.1`。

4. `src/preset_install.rs`
   - 新增 `include_str!("../dsh-tba-preset/tba-tool-serve.js")` 常量 `TBA_SERVE_JS`。
   - 写 tba 预设 bundle 时写入 `tba-tool-serve.js`（与 package.json / cordis.patch.yml / identity-shadow.js / tba-delegation-rule.js 同批）。
   - bridge 安装改为按内嵌内容比较 package.json / cordis.patch.yml / index.js；同版本 + 同 link 但内容不一致也不再 skip，会覆盖落盘源文件。
   - 更新受版本 bump 影响的单测期望，并新增 `embedded_tba_serve_plugin_is_present` 断言内嵌插件、job kind/owner 和 bridge 版本。

5. `src/ops.rs`
   - AGENTS.md 生成模板里的 tba sub 常驻监听规则改为「必须用 `serve_start()`（`serve_list/serve_output/serve_kill` 管理）」，明确禁止 `run_in_background` / 普通 `job_*` 启监听和 `job_output` 轮询 serve job。
   - 单测 `entry_requires_background_execution_for_sub_watch` 改为 `entry_requires_serve_start_for_sub_watch`，断言新文案并反向断言旧 `run_in_background: true` / `never poll it with job_output` 文案已清掉。
   - 未改 persona，也未直接改工作区 AGENTS.md（按约束）。

6. `.archive-tmp/verify-serve-filter.mjs`（新增验证脚本）
   - 直接 import 真实 bridge `apply()`，用 fake agent 覆盖四个投递入口和 inbox fallback，断言 tba sub notice 被静音、普通 completion 不被静音。

## 验证命令与输出摘要

1. JS 语法 + 过滤行为：

```powershell
cd D:\dev\mcp
node --check dsh-tba-bridge/index.js
node --check dsh-tba-preset/tba-tool-serve.js
node .archive-tmp/verify-serve-filter.mjs
```

输出：

```
PASS: tba sub tool-jobs notice silenced; normal completion delivered
```

断言覆盖 `send/followup/steer/inject` 四个入口，以及 `agent/inbox/inserted` 兜底；普通 `background tba sub worker` / `background build` completion 和非 notice 消息均通过。

2. MSVC 离线测试 + release 构建：

```powershell
$env:PATH = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
$env:LIB  = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
Set-Location D:\dev\mcp
cargo +stable-x86_64-pc-windows-msvc test --offline
cargo +stable-x86_64-pc-windows-msvc build --release --offline
```

输出摘要：

```
test result: ok. 232 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
Finished `release` profile [optimized] target(s) in 15.68s
warning: field `paths` is never read (src/ui.rs:172, 既有 warning)
```

3. 当前 profile bridge link 目标同步（SHA-256 一致）：

```powershell
Copy-Item D:\dev\mcp\dsh-tba-bridge\index.js C:\Users\user\tba\presets\dsh-tba-bridge\index.js -Force
Copy-Item D:\dev\mcp\dsh-tba-bridge\package.json C:\Users\user\tba\presets\dsh-tba-bridge\package.json -Force
Get-FileHash ... -Algorithm SHA256
```

输出摘要：

```
index.js     5D1B90B862C0799FE2255AF086C54C84A7E394D3CB00360049D0D4D4FDE60F33 (repo = profile)
package.json 723102A61F1F03973D36B69E2B829BFD6FD8880DF58A68FD65AF77D873A16F99 (repo = profile)
```

4. release exe 内嵌资源（Node Buffer 搜索）：

```
D:/dev/mcp/target/release/tba.exe (10632704 bytes)
FOUND    常驻监听必须用 `serve_start()`
FOUND    不许用 `run_in_background` 或普通 `job_*` 启动监听
MISSING  run_in_background: true
MISSING  常驻监听必须后台执行
MISSING  never poll it with `job_output`
FOUND    tba-tool-serve.js
FOUND    @local/dsh-tba-preset/tba-tool-serve.js
FOUND    const name = "tba-tool-serve"
FOUND    kind: "serve"
FOUND    owner,
FOUND    serve tba sub \[status:
FOUND    "version": "1.1.4"
FOUND    "version": "0.1.1"
```

同一检查对当前已部署的 `C:\Users\user\tba\tba.exe` 仍显示旧状态：`tba-tool-serve.js` / `1.1.4` / `0.1.1` 均 MISSING。

## 未解决项

- 未部署 `tba.exe` / `tbagui.exe`：检查到用户进程 `tba` PID 11352，路径 `C:\Users\user\tba\tba.exe`，文件被占用。按要求未强杀。需要用户关闭该进程后执行：
```powershell
Copy-Item D:\dev\mcp\target\release\tba.exe  C:\Users\user\tba\tba.exe  -Force
Copy-Item D:\dev\mcp\target\release\tbagui.exe C:\Users\user\tba\tbagui.exe -Force
```
- 未重启 DSH、未跑 `tba done/close/ask`，因此没有做一次真实 DSH 会话里的 `serve_start()` 端到端结算观察；bridge 过滤行为由上述直接调用真实源码的脚本验证。
- 当前 profile 已 link 到仓库 `dsh-tba-preset` 和新 bridge 目录，DSH 重启后会加载新的 serve 插件与 bridge；但 GUI「一键安装」的新 bundle 要等上面的 exe 部署后才生效。
- 现有工作区 `AGENTS.md` 仍是旧文案，本轮按约束未直接改它，也未 bump crate 版本；其版本标记仍是 v0.2.72，普通 `tba go/sub` 的版本门不会自动重写。需要对旧项目跑一次 `tba refresh`（或后续发版 bump 版本）才能让新模板落到已有 AGENTS.md。

REPORT=D:\dev\mcp\.archive-tmp\fix-serve.md; claim=none; status=ok