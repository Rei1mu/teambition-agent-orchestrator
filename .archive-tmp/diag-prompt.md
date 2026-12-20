# diag-prompt：AGENTS.md / persona 提示词冲突与 tba sub 唤醒路径只读诊断

结论摘要：
- 两套指引确实冲突。persona suffix 已改成 serve_start；AGENTS.md 仍硬性要求 run_in_background: true，并禁止 job_output 轮询。
- AGENTS.md 这句不是早期插件写入，也不是找不到来源的手工编辑：由 tba CLI 的 Rust 生成器写入，模板在 src/ops.rs:5939，实际落盘在 src/ops.rs:6028。
- 历史里没有“改成 serve_start 又被回退”的已提交记录；serve_start 只出现在当前工作树的未提交改动。run_in_background 规则由 6c21770 引入，job_output 禁令由 f932609 补齐。
- 用户假设作为持续根因之一成立概率较高，估计约 0.65–0.75；但不是唯一根因，diag-serve.md 的根因 #1/#2 仍可能并存。
- 最小修复建议：两者都改，但主改 AGENTS.md 生成模板；persona 只做一句收紧。若严格只选一处，必须先改 AGENTS.md 生成模板。

## 1. 两处冲突原文

### 1.1 persona suffix（当前工作树）

D:\dev\mcp\dsh-tba-preset\cordis.patch.yml:29：

    suffix: 'tba sub listener: use serve_start(); manage it with serve_list/serve_output/serve_kill. Normal background jobs still use job_*. Bridge wakes you.'

D:\dev\mcp\dsh-tba-preset\cordis.patch.yml:139：

    suffix: 'tba sub listener: use serve_start(); manage it with serve_list/serve_output/serve_kill. Normal background jobs still use job_*. Bridge wakes you. Tools run via run_code PTC; batch ps/grep/tba calls inside one program when practical.'

同文件 :38 的设计注释写得很明确：tba sub 的例外写进 persona suffix，persona 顺序 order 10200，排在 tool-jobs 之后，意图是让模型最后看到。当前工具定义也一致：dsh-tba-preset/tba-tool-serve.js:147 注册 serve_start，:148 的描述同样带 “Normal background jobs still use job_*.”。

### 1.2 项目 AGENTS.md

D:\dev\mcp\AGENTS.md:26 原文：

    **`tba sub` 常驻监听必须后台执行**（`run_in_background: true`），不许前台等待；别用 `job_output` 轮询（never poll it with `job_output`），唤醒由 bridge 注入。领到任务后不退出，继续监听；派完子代理不要再挂一条 `tba sub`，原监听还在跑，只有没有 running 的 sub job 时才补挂。

这句与 persona 的 “use serve_start()” 直接冲突；而 “Normal background jobs still use job_*” 又容易被模型泛化到 tba sub。当前会话系统提示也注入了 AGENTS.md 内容，所以这不是静态文件里的死文案，而是模型实际可见的高优先级规则。

## 2. AGENTS.md 这句是谁生成的

生成链是 tba CLI Rust 代码，不是 DSH 插件直接写 AGENTS.md：

- src/ops.rs:5919 `fn ensure_entry_at(...)`，:5920 拼出 `dir.join("AGENTS.md")`。
- src/ops.rs:5939 是该句的模板原文，仍写着 run_in_background: true 和 never poll it with job_output。
- src/ops.rs:6015 把 entry 推入最终文本，src/ops.rs:6028 `std::fs::write(&path, s).ok()?;` 是实际写入点。
- 版本门：src/ops.rs:5708-5712 用 CARGO_PKG_VERSION 生成 begin/end 标记；src/ops.rs:5968-5979 若 begin/end 都是当前版本就直接返回，不重写。当前 AGENTS.md:1/:52 是 v0.2.72，Cargo.toml 工作树版本也已从 0.2.68 改为 0.2.72，所以只改模板而不 bump 版本或做 force refresh，旧项目里的这句话不会自动被覆盖。
- 调用入口：src/ops.rs:5756 `ensure_entry_in` 调 `ensure_entry_at`；src/ops.rs:5763 `refresh_agents_at` 在 :5772 摘版本、:5773 调 `ensure_entry_at`，src/cmds.rs:1576 是 `tba refresh` 的调用点；src/ops.rs:6154-6155 表明空队列也补入口；src/create.rs:125 建项目时也调用 `ops::ensure_entry_in(store, dir)`，src/cmds.rs:872/:1004 只是打印路径。
- src/preset_install.rs 不写 AGENTS.md。它只在 :12 include_str!("../dsh-tba-preset/cordis.patch.yml") 把 persona 文案编进 bundle，:544 附近把 bundle 文件写到预设目录。即：persona 由预设安装链分发，AGENTS.md 由 tba 生成器写，二者是两条独立链。
- 回归测试也在固化旧文案：src/ops.rs:8084-8097 的 `entry_requires_background_execution_for_sub_watch` 明确断言生成结果含 run_in_background、常驻监听必须后台执行、never poll it with job_output。修模板必须同步改这些断言。

补充：`git blame -L 26,26 -- AGENTS.md` 和 `git blame -L 5939,5939 -- src/ops.rs` 都显示 “Not Committed Yet”，说明当前文件行是工作树重新生成/修改的状态；但规则本身在已提交历史里有明确来源（下一节）。

## 3. git 历史定位

执行过：`git log -S "run_in_background" --oneline -- AGENTS.md`、`git log -p -S "run_in_background" -- AGENTS.md`、`git log -S "serve_start" --oneline --all`、`git log -p -S "serve_start" -- dsh-tba-preset/cordis.patch.yml`、`git blame ...`、`git show <commit> -- <files>`。

关键提交：

- `6c2177023bcfe502b1a962d2da15cfd67c80e8d6` — `v0.2.63: tba sub 监听必须后台执行；AGENTS.md 版本号只写 bootstrap 一处`（2026-11-20）。`git log -p` 显示它在 AGENTS.md 新增“tba sub 常驻监听必须后台执行：... 挂监听时一律用后台 job（run_in_background: true）...”，并在 src/ops.rs 同步加入生成规则。这是这条 tba sub 专属规则的源头。
- `f93260935e267b32450623a3805bab7334bb14b0` — `v0.2.68: 三模式产品化(tba/tbaptc/chat) + lead单任务/sub联动/preset一键安装`（2026-11-21）。`git log -S "job_output" --oneline -- AGENTS.md src/ops.rs` 三次都指向它；它把文案补成当前形态（After attaching, never poll it with job_output ... wake-ups arrive via the bridge），并把 persona suffix 改成 `tba sub: pwsh-lite(command="tba sub", run_in_background=true). Keep it running: never job_output or job_kill it. Bridge wakes you.`，tbaptc 模式同样带 PTC 后缀。
- persona 源头链：`8616c2dbae115f7a9c3b5132cee8027f517fc558` — `v0.2.66: tba模式 persona 加 suffix 提醒 tba sub 后台跑(bundle v1.0.1)`，第一次把 run_in_background=true 写进 persona；`120db32878e3489b913403d616c3b32065d5a455` — `v0.2.67: tba模式 suffix 改英文精简提示(bundle v1.0.2)`，英文重写但仍要求 pwsh(..., run_in_background=true)。
- `git log -S "run_in_background" --oneline -- AGENTS.md` 还列出更早的相关提交（d2192c0、6f4bcb8、1e181fb、83f0ab8、c5a39ab、197cf39、5bd3fcf），它们主要是 ask/等待者/后台常驻机制的演进，不是当前 tba sub 专属句的引入点。

是否被回退：没有。`git log -S "serve_start" --oneline --all` 返回空；`git log -p -S "serve_start" -- dsh-tba-preset/cordis.patch.yml` 也返回空。当前 `git diff -- dsh-tba-preset/cordis.patch.yml` 显示两处 suffix 从 `pwsh-lite(... run_in_background=true) ... never job_output or job_kill it. Bridge wakes you.` 改成 `tba sub listener: use serve_start(); ...`，同时新增 tba-tool-serve 插件挂载。也就是说，是“刚改成 serve_start 尚未提交”，不是“曾提交后被回退”。

## 4. 假设评估：普通 background job 会不会让 bridge 静音失效

机制链成立：

- AGENTS.md:26 明确让模型用 run_in_background: true。若模型服从它，pwsh-lite 会走 dsh-pwsh-lite/index.js:229-233：registry.start 传 kind=pwsh、label=args.command、owner=exec.agent.id。若 command 是 `tba sub`，就是普通 owned background job。
- diag-serve.md:88-92（根因 #3）已写明：这类 job 的 completion 由 dsh-tool-jobs 负责，source.kind=tool-jobs；bridge 明确只静音 tba-tool-serve notice，所以老唤醒路径照旧。
- 当前工作树 dsh-tba-bridge/index.js:200-209 比 diag-serve.md 记录时多了一条窄化规则：除 source.kind 为 tba-tool-serve 外，也静音 source.kind=tool-jobs 且 summary 以 “serve tba sub [status:” 开头的 notice。但普通 pwsh-lite job 的 kind 是 pwsh、label 是 tba sub，其 completion summary 不会匹配该 serve 前缀；所以新过滤仍不覆盖根因 #3。tba-tool-serve.js:15 的 serve label 也是 `tba sub`，区分靠 kind=serve 生成的 serve 前缀。
- 反过来，若用 serve_start：tba-tool-serve.js:167-176 起的是 owner job，kind=serve、label=tba sub，正好落进当前 bridge 的窄化规则；这解释了为什么修复方向从普通 background job 转到 serve_start。

概率判断：作为“tba-tool-serve 静音看起来仍无效、问题一直没解决”的持续原因之一，约 0.65–0.75（较高）。理由是：指令冲突实际可见且措辞强制；普通 background job 的唤醒链在代码上完整成立；当前 persona suffix 虽已改 serve_start，但仍是工作树未提交，且 “Normal background jobs still use job_*” 留下理解空间。不给更高是因为 diag-serve.md 的根因 #1（serve/controller 闭环、端到端过滤尚未复验）和 #2（分发链仍是旧 bundle）独立存在，也能造成“没解决”。因此本假设不应被视为唯一根因。

## 5. 最小修复建议（只建议，未改）

建议“两者都改”，但权重不同：

1. 必须改 AGENTS.md 生成模板 src/ops.rs:5939。把 tba sub listener 的唯一启动方式写成 serve_start()，明确禁止 run_in_background / 普通 job_* 启 tba sub；never job_output 可以保留为“serve_* 工具不要用 job_output 轮询”，不要再作为“用 run_in_background 启监听”的配套动作。同步改 src/ops.rs:8084-8097 的断言。由于版本门存在，还要 bump crate 版本（或提供一次显式 force refresh）才能覆盖现有 v0.2.72 的 AGENTS.md；否则只改源码不会自动生效。
2. 建议同步收紧 persona suffix（cordis.patch.yml:29、:139）。当前 “use serve_start(); ... Normal background jobs still use job_*.” 的意图是好的，但结合 AGENTS 老文案容易被误读。改成类似 “tba sub listener MUST use serve_start; never run_in_background or job_* for tba sub; normal long jobs may still use job_*.” 更稳。若严格追求最小改动，可暂不改 persona，因为它已指向 serve_start；但冲突风险会继续存在。
3. 不要只改 persona 文案。AGENTS.md 会自动重写，是项目内更稳定、更权威的规则源；只改 persona 会被下次 tba 生成/refresh 的旧 AGENTS 文案继续对冲。

REPORT=D:\dev\mcp\.archive-tmp\diag-prompt.md; claim=none; status=ok