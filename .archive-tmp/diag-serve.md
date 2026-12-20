# diag-serve：tba-tool-serve / bridge 过滤「仍没解决」只读诊断

结论先行：当前运行的 DSH 会话确实加载了新插件名（工具清单已有 serve_start/serve_list/serve_output/serve_kill），profile 里被解析到的 preset/bridge 文件与仓库源码哈希一致，source.kind 与过滤条件也确实改成 tba-tool-serve。真正可疑点有两个：① serve job 故意做成 unowned，但没有全局 job controller 时 serve_start 会直接失败；有全局 controller 时 tool-jobs 仍会发 source.kind='tool-jobs' 完成通知，而 bridge 明确不静音它。② 改名只落在工作树和当前 profile 的直接 link；tba.exe 仍内嵌旧 1.1.3 bundle（旧 tool-serve.js / 旧 patch），GUI 一键安装会写回旧文件。

## 1. 环境与定位

- DSH_PROFILE=desktop
- DSH_PROFILE_DIR=C:\Users\user\.dsh\profiles\desktop
- DSH_INSTALL_DIR=D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh
- DSH_NODE_EXECUTABLE=D:\dsh\DeepSeek Harness.exe
- 运行 CLI 版本：@deepseek-ai/dsh 0.2.2-rc.5（D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh\package.json:4）
- 已按 skill dsh-doc 的 references/locate-docs.md 与 references/plugin-development.md 定位；未改文件、未安装/启用/禁用插件、未重启 DSH、未跑 tba ask/close。

## 2. 已安装 vs 仓库差异清单

### 2.1 当前 profile 实际解析路径

- C:\Users\user\.dsh\profiles\desktop\package.json:10  @local/dsh-tba-preset: link:D:/dev/mcp/dsh-tba-preset
- C:\Users\user\.dsh\profiles\desktop\package.json:18  dsh-tba-bridge: link:C:/Users/user/tba/presets/dsh-tba-bridge
- C:\Users\user\.dsh\profiles\desktop\package.json:26,34 两个包均在 dsh.profile.bundles 中
- C:\Users\user\.dsh\profiles\desktop\pnpm-lock.yaml:23-25,47-49 与上面 link 目标一致
- node_modules\@local\dsh-tba-preset 是 junction → D:\dev\mcp\dsh-tba-preset
- node_modules\dsh-tba-bridge 是 junction → C:\Users\user\tba\presets\dsh-tba-bridge

### 2.2 哈希核对（SHA-256 前 16 位）

| 仓库文件 | 已安装文件 | 结论 |
|---|---|---|
| D:\dev\mcp\dsh-tba-preset\package.json 26A80DB906971776 | C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset\package.json 26A80DB906971776 | 一致 |
| D:\dev\mcp\dsh-tba-preset\cordis.patch.yml DA7F5E7CEBBEB2E | ...\@local\dsh-tba-preset\cordis.patch.yml DA7F5E7CEBBEB2E | 一致 |
| D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js 1BC7248B4F3AC932 | ...\@local\dsh-tba-preset\tba-tool-serve.js 1BC7248B4F3AC932 | 一致 |
| D:\dev\mcp\dsh-tba-bridge\index.js 6192EA3D766AD36B | C:\Users\user\tba\presets\dsh-tba-bridge\index.js 6192EA3D766AD36B；profile node_modules\dsh-tba-bridge\index.js 6192EA3D766AD36B | 一致 |
| D:\dev\mcp\dsh-tba-bridge\package.json 6B76C78B591F952 | C:\Users\user\tba\presets\dsh-tba-bridge\package.json 6B76C78B591F952 | 一致 |
| D:\dev\mcp\dsh-tba-bridge\cordis.patch.yml 7242083A6B17360C | C:\Users\user\tba\presets\dsh-tba-bridge\cordis.patch.yml 7242083A6B17360C | 一致 |

因此：当前 profile 解析到的文件 = 仓库当前源码，不存在“源码改了但当前 link 没同步”的差异。

### 2.3 已安装内容逐项核对

- preset 版本：C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset\package.json:3 = "version": "1.1.4"。
- tba-tool-serve.js：
  - D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js:12 const name = "tba-tool-serve"
  - :152 通知 kind: "tba-tool-serve"（这是 source.kind，正确改了）
  - :197 ctx.jobs.start({ kind: "serve", ... })（job kind 仍是 "serve"，上一轮误报已排除；这里无需改名）
  - :196 起没有 owner 字段 —— 关键，见根因 #1。
- preset 两处挂载：
  - D:\dev\mcp\dsh-tba-preset\cordis.patch.yml:63-64 tba 模式 id: tba-tool-serve / name: @local/dsh-tba-preset/tba-tool-serve.js
  - :169-170 tbaptc 模式同名同路径。
- bridge 过滤：
  - C:\Users\user\tba\presets\dsh-tba-bridge\index.js:200-202 isTbaToolServeCompletionNotice() 要求 source.kind === 'tba-tool-serve' && source.form === 'notice'
  - :204-223 包裹 agent.send/followup/steer/inject
  - :271-274 先处理已存在 agents，再 agent/created global 监听
  - :275-284 agent/inbox/inserted 兜底 remove
  - :206-207、:258-261 明确写着 tool-jobs 的 completion 必须照常唤醒，不在过滤范围内。
- 仓库残留旧名：用正则 (^|[^a-zA-Z-])tool-serve([^a-zA-Z-]|$) 搜 D:\dev\mcp，count=0。旧精确名在仓库无残留，但在 tba.exe 和 C:\Users\user\tba\presets\dsh-tba-preset 仍存在。

### 2.4 真正不一致的地方：分发/安装链

- C:\Users\user\tba\tba.exe 与 D:\dev\mcp\target\release\tba.exe 同时间 2026-11-22T23:59:51+08:00；源码 dsh-tba-preset\package.json / cordis.patch.yml / tba-tool-serve.js 和 bridge\index.js 是 2026-11-23T00:39:34~35+08:00，晚于 exe 约 40 分钟。
- 从 tba.exe 二进制抽出：内嵌 @local/dsh-tba-preset 版本 1.1.3；内嵌 patch 仍为 "- id: tool-serve" / "name: @local/dsh-tba-preset/tool-serve.js"；搜不到 tba-tool-serve.js、tba-tool-serve、1.1.4。
- D:\dev\mcp\src\preset_install.rs:11-14 只 include package.json / cordis.patch.yml / identity-shadow.js / tba-delegation-rule.js，没有 include tba-tool-serve.js；:533-539 写 tba 预设 bundle 时也没有写 tba-tool-serve.js。即使重新构建，GUI 一键安装也不会把新插件文件写到落盘目录。
- C:\Users\user\tba\presets\dsh-tba-preset 当前只有 cordis.patch.yml、package.json 两个文件；package.json:3 还是 1.0.4，patch 里没有 serve 插件。若 profile 被一键安装改成 link 到该目录，serve_* 工具会消失。
- bridge 的 package.json version 仍是 0.1.0（D:\dev\mcp\dsh-tba-bridge\package.json:3）。preset_install.rs:488-499、564-576 用版本 + link 目标判断；版本相同且 link 已指向 bridge_dir 时会 skip，不保证把新 bridge index.js 写进落盘目录。当前安装副本恰好是手工同步过的，但分发链不可靠。

## 3. 当前会话加载与过滤生效判断

- 当前系统工具清单已有 serve_start/serve_list/serve_output/serve_kill，同时有 job_kill/job_list/job_output。说明 tba-tool-serve 这个插件名已经生效，tool-jobs 也在；不是插件没挂上/名字没改的问题。
- C:\Users\user\tba\data\_bridge-debug.jsonl 共 16 行，最后一行 :16 2026-11-22T16:58:44.222Z phase=started ctxHasAgents=true，对应本地 00:58:44。_bridge-status.json:2-6 同。说明 bridge 已在当前 DSH 进程加载，agent 注册表可用。
- 日志里没有 tba-tool-serve-completion-notice-removed，也没有别的唤醒记录；说明过滤器已注册但尚未被一次 serve 结算触发。只读诊断没有调用 serve_start 制造一次结算，因此端到端“过滤确实拦住通知”仍未验证，不能据此宣布修复。
- agent/created 时机不是明显漏洞：bridge 在 apply 时先遍历 ctx.agents.list()，再监听 agent/created（index.js:271-274）；agent/inbox/inserted 另有兜底（:275-284）。

## 4. 最可能根因（按概率排序）

### #1 serve job 是 unowned，但完成/控制器路径没闭环（当前会话行为最可疑）

证据链：

- tba-tool-serve.js:4-7 注释就说 listener 是 unowned job，目的是避开 dsh-tool-jobs 的 scoped completion reporter。
- tba-tool-serve.js:196-211 ctx.jobs.start({ kind: "serve", label: LABEL, toolCall: ..., ... }) 没有 owner；jobs-local start() 在 spec.owner undefined 时 owner=undefined（D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-jobs-local\src\index.ts:214-216,372-383）。
- jobs-local servesOwner()：只有 global controller 非空才服务 unowned owner（src\index.ts:393-397）。若没有全局 tool-jobs controller，serve_start 直接抛 background jobs unavailable: no job controller serves this agent（src\index.ts:216-220）。历史会话已真实出现：C:\Users\user\.dsh\storages\session_projcache\sessions\session-b84391ef-43d4-41e9-b7ed-cdbf256e92a0.json:98-105。
- 若存在 global controller，unowned job 的 settled 事件会投递给 global scoped 订阅（jobs-local\src\events.ts:81-91，尤其 :88）。tool-jobs 的 completion 投递在 dsh-tool-jobs\src\index.ts:370-410 生成 source: { kind: 'tool-jobs', form: 'notice', ... } 并 followup/inject。bridge 明明放过它（dsh-tba-bridge\index.js:206-207、258-261），所以仍会唤醒。
- 也就是说：无全局 controller → serve_start 不可用；有全局 controller → 第二条 tool-jobs 完成唤醒仍在。单纯把自定义通知 source.kind 改名/过滤，不能覆盖这两种结果。

### #2 分发/一键安装仍是旧的 1.1.3 / tool-serve.js（复发或换 profile 时最高概率）

证据见 2.4。当前会话因为 profile 直接 link 到 D:\dev\mcp\dsh-tba-preset 才看到新文件；用户若点 GUI“安装 tba 预设+插件”、重装或换 profile，会写到 C:\Users\user\tba\presets\dsh-tba-preset，拿到旧 patch / 旧版本 / 缺失的新插件文件。Rust 未动正是关键：include_str 是编译期快照，工作树改名不会改变已部署 exe。

### #3 仍在用普通 background job 启动 tba sub

- D:\dev\mcp\dsh-pwsh-lite\index.js:229-233 普通 run_in_background 会 owner: exec.agent.id；这类 job 的 completion 由 tool-jobs 负责，source.kind='tool-jobs'（dsh-tool-jobs\src\index.ts:384-394）。
- bridge 只静音 tba-tool-serve notice，明确不静音 tool-jobs（dsh-tba-bridge\index.js:206-207）。
- preset persona 文案只“建议”用 serve_start（cordis.patch.yml:29、:139），模型/旧规则仍可能走 pwsh-lite run_in_background 或普通 job_*，于是老唤醒路径照旧。

### 已排除

- 插件未挂载/名字未生效：工具清单和 hash 证明已生效。
- 当前 link 文件没同步：hash 全部一致。
- job kind "serve" 被误改：line 197 仍是 serve；这是正确设计，不是故障点。
- bridge agent/created 漏装：已有遍历 + 事件 + inbox 三层。

## 5. 最小修复建议（只给建议，未改文件）

1. 先做一次可验证复现：在一次性会话调用 serve_start()，然后让 tba sub 正常结算，查 C:\Users\user\tba\data\_bridge-debug.jsonl 是否出现 tba-tool-serve-completion-notice-removed。
   - 若 serve_start 报 JOB_CONTROLLER_UNAVAILABLE：根因 #1 前半成立。最小改法是让 tba-tool-serve 自己 attach 一个能服务 unowned job 的 controller，或改成 owned job 并按 job.kind === 'serve' 精确过滤；不要再依赖“unowned 就一定不会有 tool-jobs notice”。
   - 若 serve_start 成功但结算仍唤醒：查唤醒消息的 source.kind。若为 tool-jobs，根因 #1 后半成立。最小改法是在 bridge 的同一过滤函数里只针对 label === 'tba sub' / job.kind === 'serve' 的 tool-jobs notice 补一条静音，其他 tool-jobs completion 保留。
2. 修分发链：在 src\preset_install.rs 增加 include_str!("../dsh-tba-preset/tba-tool-serve.js") 并把它写进 tba 预设的 write_bundle_files；重新构建并部署 tba.exe（target\release\tba.exe → C:\Users\user\tba\tba.exe）。同时给 bridge bump version 或改成按内容 hash 写 source，避免 0.1.0 同版本 skip。
3. 明确只用 serve_start 启 tba sub；不要再用 pwsh-lite run_in_background 或普通 job_* 启它，否则命中根因 #3。
4. 若目标是“完全不靠消息过滤”，可考虑让 tba sub 的 task-ready/user-reply 唤醒走 bridge HTTP 单一入口，所有 job completion 一律 quiet；但这是方案调整，不是当前最小修复。

REPORT=D:\dev\mcp\.archive-tmp\diag-serve.md; claim=none; status=ok
