# serve wake 快路径失效修复报告（agent-2 / clm-18ea7c8096879b50-0）

## 结论

会话日志铁证：notice 完全匹配旧过滤条件，却仍由 `owner.followup()` 进入 inbox 并触发 turn；晚路径 `agent/inbox/inserted` 没有写任何 diag。结论是**按 agent 实例打补丁不可靠**（clear/resume 可换实例、装载时机也可能漏）。本次改为**实例 + 原型双层包装**，并在每次 `tools/pre-execute` 再补装一次；serve notice 在 `followup/inject/steer/send` 入口直接丢弃，`wakeDriver` 根本不会被调用。源码与安装副本已同步，未部署 exe。运行中的 DSH 需重载 bridge 插件（或重启 DSH）才生效。

## 硬证据（D:\dev\mcp\session-decoded.jsonl）

- seq712（文件 714 行）：`job/settled serve-f2a2cb89bf4e48a7 kind=serve label=tba sub status=completed detail="exit code: 1"`，owner 是主会话 `session-188ed88e-…`。
- seq713（715 行）：`agent/inbox/spliced target=next-turn inserted[0].source={kind:"tool-jobs", form:"notice", summary:"serve tba sub [status: completed, exit code: 1]"}` —— 旧 `isTbaToolServeCompletionNotice` 对此必然返回 true。
- seq714（716 行）：`turn/start turn=22`，wake 已触发。seq715（717 行）才出现 `removedCount:1`，晚于 turn 启动；seq717（719 行）同一 notice 以 `user/message` 进入模型上下文。
- `_bridge-debug.jsonl` 主会话期间无任何 `tba-tool-serve-completion-notice-removed` / 拦截记录；只有 `started`。说明晚路径未生效，快路径也没拦住实际投递者。
- DSH 源码（安装版本 0.2.2-rc.5）：`dsh-tool-jobs/lib/index.js:322-357` 用 `ctx.get('agents').get(owner)` 取 owner 后 `owner.followup()` / `owner.inject()`；`dsh-agent-loop/src/agent.ts:171-181` 的 `send()` 先 splice 再 `wakeDriver()`，且注释明确“idle 时即使消息被清空也照开 turn”——所以 inbox 摘消息永远挡不住 wake，必须在投递入口拦。
- 时间线：主进程 04:22:04 启动、bridge 04:22:06 写 started；会话 04:25:18 创建；bridge 文件最后修改 05:34:41，主进程装载的是更早版本。旧版本同样是实例包装，但实例补丁对 clear/resume 后的新实例无效，且装载时机/事件订阅不能保证覆盖实际 owner。

## 修复（dsh-tba-bridge/index.js，源码 + C:\Users\user\tba\presets\dsh-tba-bridge\index.js）

1. `installTbaToolServeCompletionNoticeFilter(agent, diag)` 同时 patch **agent 实例与 `Object.getPrototypeOf(agent)`** 上的 `send/followup/steer/inject`；原型补丁保障 clear/resume 后新建的同会话 agent 也继承拦截器。每个目标用 symbol 防重复，冻结对象用 try/catch 跳过。
2. 快路径命中时写 diag `serve-notice-dropped-fast`（agentId/method/messageId），安装成功写 `serve-filter-installed`（targets），便于现场确认。
3. 在已有 `tools/pre-execute` hook 开头再调一次 `guardTbaToolServeCompletion(exec.agent)`：每次工具调用都给当前实际 agent 补装，消除装载时机与实例替换造成的漏网。
4. `agent/inbox/inserted` 晚路径加 `prepend: true`，仅作 UI 清理兜底（不依赖它挡 wake）。
5. 过滤条件保持上一轮的 job-kind 匹配：`source.kind='tba-tool-serve'` 或 `tool-jobs` 通知 summary 以 `serve` 开头，另加正文 `background job serve-` 兜底；普通 job 通知照常唤醒。

## 验证（可复现）

1. `node --check dsh-tba-bridge/index.js` → SYNTAX_OK。
2. 从源码抽出 `isTbaToolServeCompletionNotice` / `installTbaToolServeCompletionNoticeFilter` 在 Node 中跑：agent A 安装后，创建**共享同一原型的新 agent**（模拟 clear/resume 换实例），对新 agent 调 `followup/inject` 及旧实例调 `steer` 投递 serve notice → 零 `send()` 调用、零 inbox 插入；普通 `pwsh` notice 仍正常 `followup→send`。diag 出现 1 条 `serve-filter-installed` + 3 条 `serve-notice-dropped-fast`。RESULT_OK。
3. 用 `session-decoded.jsonl` seq713 的真实 notice（id `08e38fd2-…`）喂给补丁后的 `followup`：delivery calls 为空，diag 精确记录 `serve-notice-dropped-fast / method=followup / messageId=08e38fd2-…`。REPLAY_OK。
4. 三处文件哈希一致：仓库源码 / 安装副本 / profile node_modules，均为 `79eeab0d67727cfb…`。
5. 用户侧复验：重载 bridge 后先 `serve_kill` 当前 serve job 或等它自然退出；主会话不应新开 turn，`_bridge-debug.jsonl` 应出现 `serve-filter-installed` 与 `serve-notice-dropped-fast`；普通后台 job 完成仍应唤醒。

## 说明

- 按用户要求尝试联网核对 GitHub `deepseek-ai/deepseek-harness` 的 tool-jobs 源码/README：`raw.githubusercontent.com` 与 `github.com` 均被本机代理解析到 127.0.0.1，web 引擎全部失败。改用运行中的 DSH 0.2.2-rc.5 安装包内同路径源码（src 与 lib 交叉核对）作为协议依据，未凭记忆推断。
- 未部署 exe；JS 插件改动需要重载 `dsh-tba-bridge` 或重启 DSH 才对现有会话生效。

## 产物

- 修改文件：dsh-tba-bridge/index.js、C:\Users\user\tba\presets\dsh-tba-bridge\index.js
- 本报告：docs/serve-wake-quick-filter-fix-report.md
