# agent-2 调研报告：serve listener 提示词来源 & 跨会话 kill 可行性

claim_id: clm-18ea8b3126a796f4-0
项目: tba-cli (D:\dev\mcp)，v0.2.84
运行时: DSH Desktop，PROFILE=desktop，INSTALL=D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh
检索: dsh-doc skill 的 locate-docs 方法；DSH_NODE_EXECUTABLE + ELECTRON_RUN_AS_NODE=1 做 asar-aware fs 扫描（native grep 进不了 asar）。

---

## Q1：那两句能不能去掉？

### 结论
1. **两句话都不是 harness 核心 SDK 描述，都是本地 preset/bundle 注入**，来自 profile 里的 `@local/dsh-tba-preset` v1.1.14。
2. **可以改 preset/bundle 去掉**。改的是源码里的 preset 源文件（不是直接改 profile 已装副本），改完重建 tba.exe + 部署 + `tba refresh`/GUI 安装 + 重启 DSH，新会话生效。
3. **风险**：这两句是「别用 job_*/ps 后台起 tba sub」的常驻提醒。去掉后主要是 agent 用错工具；有兜底但都偏弱。建议不要整句删，改成更短的正向约束。

### 来源定位（依据）

**系统提示词那句**（persona suffix / systemPrompt section 机制）：
- 已装副本：`C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset\cordis.patch.yml`
  - L29（tba 模式）：`suffix: 'tba sub listener: use serve_start(); manage it with serve_list/serve_output/serve_kill. ...'`
  - L142（tbaptc 模式）：同一句，末尾多 `Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.`
- 源码（权威源）：`D:\dev\mcp\dsh-tba-preset\cordis.patch.yml` L29、L142。用户给的原句 "only serve_start()/serve_list/serve_output/serve_kill" 与源码一致；已装副本措辞是 "use serve_start/serve_list/serve_output/serve_kill"，说明 profile 副本比源码旧（版本漂移）。已装 package.json version=1.1.14。
- 机制：`@deepseek-ai/dsh-persona` 插件 `config.suffix` → `ctx.systemPrompt.section()`。preset 声明是 bundle patch（cordis.patch.yml 顶层 `- insert: id: preset-tba / preset-tbaptc`）。
- 位置排序：patch L35-37 注释写明「tba sub 的例外写进 persona suffix（order 10200，排在 tool-jobs 之后，模型最后看到）」。

**SDK 工具描述那句**（tool description，不是 systemPrompt section）：
- 已装副本：`C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset\tba-tool-serve.js` L175：
  `description: "Start (or reuse) the tba sub listener; manage it with serve_list/serve_output/serve_kill. Do not start or manage this listener with job_* or ps run_in_background; use serve_start/serve_list/serve_output/serve_kill."`
- 源码：`D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js` L175（同名同句）。
- 机制：`ctx.tools.register(defineTool({ name:"serve_start", description: ... }))` 注册，description 直接进 SDK ToolArgsMap 注释（本会话工具列表可见）。

**不是核心 SDK**：asar-aware 全量扫描 `D:\dsh\resources\app.asar\dsh`（27167 项 / 23074 文件）对 4 个字面串 0 命中；命中只在 profile 的 `@local/dsh-tba-preset`。核心 `dsh-jobs` / `dsh-tool-jobs` 只有通用 job owner 说明，没有 tba 专属措辞。

### 可行改法（建议，未动手）
1. **只改源码，不直接改 profile 副本**。`src/preset_install.rs` 用 `include_str!` 内嵌 preset 文件（L11-17），`write_bundle_files()`（L141-152）按内容比对覆盖；`tba refresh`/GUI 安装会把 profile 副本重写回内嵌内容。直接改 profile 会被下一次 refresh 冲掉。
2. 具体文件/行：
   - `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml` L29 与 L142 的 persona `config.suffix`（tba、tbaptc 两处都改）。
   - `D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js` L175 的 `description`。
3. 之后：bump `dsh-tba-preset/package.json` 的 version（preset_install.rs L479-482 版本门），`cargo build --release --offline`（MSVC），按 AGENTS.md 部署 `tba.exe`+`tbagui.exe`，跑 `tba refresh`，重启 DSH。**只有新会话生效**（compositions.md：existing sessions keep the plugin revision they started with）。
4. 临时验证：直接改 profile 副本两文件 + 重启 DSH 即可，但 refresh 后会回退。

### 去掉后的风险与兜底

**风险**：
- 改用 `job_*` / `ps run_in_background` 起 `tba sub`：
  - 变成普通 job，受 dsh-jobs owner 隔离（另一 agent 读/停不了），破坏「同工作区共享一个监听」模型。
  - tool-jobs 的 completion notice 会唤醒会话（bridge 的 `guardTbaToolServeCompletion` 只为已确认 serve job 静音，见 bridge index.js L275-306、L340-350）；普通 job 通知必须放行，会中途唤醒。
  - Web 顶部停止按钮和 `serve_list` 看不到这条监听（serve 路由读的是全局 serve registry，不是 ctx.jobs）。
  - `serve_start` 的复用逻辑（tba-tool-serve.js L188-192）找不到它，再起一条会抢 CLI 锁并杀掉旧进程（cmds.rs L513-539、L1418-1440）——表现为监听秒退/被换掉。
  - shell sandbox 不传 `sandboxPolicy` 时 Windows 受限 token 写不了 `data/sub/*.lock`，报 `os error 5`（tba-tool-serve.js L11-12、L213；caps.rs BODY_DSH_LISTENER 红线 3）。
- 把 `serve_list` 当成「启动后必须复核」的步骤（历史对话出现过一次多走 serve_list，结论是行为过度执行而非指令缺陷）。

**兜底（都不强）**：
- AGENTS.md 入口块：`tba sub = 直接 serve_start()`；不许 run_in_background/job_*。工作区文件，换工作区就没了。
- `tba cap dsh-listener` 红线 2：禁用 job_*/ps 起 tba sub。但能力「用到才读」，非常驻上下文。
- serve_* 四个工具名仍在 SDK 工具表，但「为什么不能用 job_*」的理由消失。
- 建议：别整句删。persona suffix 缩成一句正向指令（如 `tba sub listener: serve_start(); bridge wakes you.`），工具描述保留 `Do not use job_*/ps run_in_background for this listener`。tool-design.md 原则是 critical constraints visible + say each fact once，二选一别两处重复。

---

## Q2：tba sub 能不能用代码 kill 同工作区其他 tba sub 监听？

### 结论
- **同一 DSH 进程内：能。** `serve_kill` 没有任何 owner 校验，可停掉该 DSH 进程里**任意** serve 监听（不限自己启动、不限同工作区）。`serve_list` 也列出全部。
- **不是 DSH job owner 隔离**：这些监听**故意不注册进 `ctx.jobs`**，所以 `JOB_FOREIGN_SESSION` / owner 授权不适用。
- **是 tba 自己的进程管理**：process-wide 全局 registry（`Symbol.for` on `globalThis`）+ CLI 文件锁/PID 抢占。
- **跨 DSH 进程**：`serve_kill` 工具够不到（registry per-process）；但新起 `tba sub` 会通过 `data/sub/*.lock` + `.pid` 杀掉同工作区旧监听进程。不同工作区 key 不同，不互杀。

### 依据（文件+行号）

**1) 不是 DSH job，owner 隔离不适用**
- `...\@local\dsh-tba-preset\tba-tool-serve.js` L4-9：方案 B，listener deliberately NOT registered in ctx.jobs，dsh-tool-jobs never observes a settlement and never wakes the owning session；L23-25、L156-160：Web header 经 bridge 读同一 registry，No ctx.jobs registration。
- 对照 DSH job 规则：`D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-jobs\README.md` L40：`A job belongs to the agent session that started it: another agent cannot read or stop it. ... the registry authorizes every control operation using the owner.`；`...\dsh-jobs\lib\index.js` L75 / `src\error.ts` L9：`JOB_FOREIGN_SESSION`。该规则只保护 ctx.jobs 里的普通 job。

**2) tba 自己的 process-wide registry，无 owner 校验**
- `tba-tool-serve.js`：
  - L26：`const SERVE_REGISTRY_KEY = Symbol.for("dsh-tba-bridge.serve-listeners.v1")`；L27-35：registry 挂 `globalThis`，Host-wide，bridge 与每个 preset agent 实例看到同一份。
  - L195 `const owner = exec.agent?.id`、L220 存进 rec.owner —— **只记录，从未用于鉴权**。
  - L263-265 `serve_list`：`[...listeners.values()].map(publicJob)`，无过滤。
  - L106-110 `getListener(id)` 只按 id 查，不查 owner。
  - L88-98 `requestStop(id, reason)` → `rec.controller.abort()` + `rec.proc?.kill()`，无 owner 检查。
  - L344-345 `serve_kill.execute` 直接 `return requestStop(args.job_id, args.reason)`，**无 owner / 同工作区校验**。
  - L188-192 `serve_start` 只为同 cwd 复用，防起第二条抢 CLI 锁；不是 kill 鉴权。
- Bridge 侧同语义：`C:\Users\user\.dsh\profiles\desktop\node_modules\dsh-tba-bridge\index.js` L145-151 同 Symbol key，L203-206 取同一 registry；L494-501 `GET /tba-serve/listeners` 返回全部；L503-526 `POST /tba-serve/kill` 按 job_id 找到就 `stopServeListener`，**无 token、无 loopback、无 owner 检查**（对比 wake L411-419、clear L468-477 都有 loopback + token）；L222-230 与 preset 的 requestStop 完全同语义。风险：本机任意进程可 POST 停监听。

**3) 跨主机/跨进程边界**
- `tba-tool-serve.js` L210-212：`env: { TBA_DSH_HOST_PID: String(process.pid) }`；注释「quitting one workspace/instance never stops listeners owned by another host」。
- `D:\dev\mcp\src\cmds.rs` L430-436 `dsh_host_pid()`：只有带该 PID 标记的监听在 host 消失时自退，不碰别的 DSH 实例/工作区。这是生命周期隔离，不是 kill 鉴权。
- registry 在 globalThis，不同 DSH 进程互不可见，`serve_kill` 跨进程无效。

**4) tba CLI 自身的进程管理（文件锁 + PID 抢占）**
- `src\cmds.rs`：L513-521 锁按 `ops::sub_key(&agent)`（工作区 cwd 哈希 + agent）命名到 `data/sub/{key}.lock` / `.pid`；L399-428 `acquire_sub_lock` 有界重试，L414「已停掉同工作区的旧监听」；L537-539 写本进程 PID；L1418-1440 `kill_old_sub_by_pid` 读 .pid，CIM 确认 `tba.exe` 且命令行含 sub、不含 serve/mortis，再 `Stop-Process -Force`；L1402-1415 `find_tba_sub_pid` 同口径。

### 对「同工作区多个会话」的直接回答
- 同一 DSH 进程、同工作区：`serve_start` 复用同一条监听（L188-192），通常只有 1 条 live；但任意 tba sub 子代理只要 `serve_list` 拿到 id 就能 `serve_kill` 停掉它（无 owner 校验），**能 kill**。
- 不同 DSH 进程、同工作区：`serve_kill` 跨不到；但新起 `tba sub` 会通过 lock/PID 杀掉旧进程，**能 kill 但走 CLI 进程管理，不是 serve_kill**。
- 若目标是「防另一个会话停我的监听」：目前没有 owner 护栏。要补只能在 `requestStop` / `serve_kill.execute` 加 `rec.owner !== exec.agent?.id` 拒绝（并同步改 bridge /tba-serve/kill 加 token/owner），但会破坏顶部 UI 统一停止和 lead 收尾场景，需评估。本次只调研未改。

---

## 改动/验证
本次为只读调研，未改任何源码/配置，未提交，未运行编译测试。
临时检索脚本：`_asar_search.cjs`、`_asar_search2.cjs`、`_run_electron_node.ps1`、`_run_electron_node2.ps1`（未提交，可删）。
