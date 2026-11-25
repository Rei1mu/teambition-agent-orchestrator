# serve job wake 过滤修复报告（agent-2 / clm-18ea7b38e11b38c8-0）

## 结论

bridge 原有静音规则按**精确文案** `summary.startsWith('serve tba sub [status:')` 识别 serve job 完成通知，只覆盖 label 恰好是 `tba sub` 的通知；任何 label 变化或 summary 形态差异都会漏过，tool-jobs 随即 `owner.followup()` 唤醒会话。已改为按 **job kind**（summary 以 `serve` 开头）匹配，并加 notice 正文 `background job serve-<id>` 兜底；同时给 agent 注册表加 `ctx.get('agents')` 回退。源码与安装副本已同步，未部署 exe。JS 插件需要重载 `dsh-tba-bridge` 或重启 DSH 才会被运行中的会话采用。

## 排查证据

- `dsh-tba-bridge/index.js:210-219`（修改前）：`isTbaToolServeCompletionNotice` 只接受 `source.kind='tba-tool-serve'`，或 `source.kind='tool-jobs'` 且 summary 精确匹配 `^serve tba sub \[status:`。
- 运行中的 DSH 0.2.2-rc.5：`dsh-tool-jobs/src/index.ts:128-130`（built `lib/index.js:163-164`）用 `` `${job.kind} ${job.label} ${statusLine(...)}` `` 生成 summary；`lib/index.js:322-357` 在结算时 `owner.followup()` / `owner.inject()` 投递通知，`followup` 会打开一轮对话（唤醒）。
- `dsh-agent-loop/src/agent.ts:171-181`：`send(..., wakeup=true)` 先 splice 再 `wakeDriver()`，所以 `agent/inbox/inserted` 兜底只能摘掉消息，不能撤销已经触发的唤醒——早拦截必须命中。
- 当前 profile 的 preset/bridge 与仓库文件哈希一致（bridge 修改前 7d11ae26…），DSH 主进程 04:22:04 启动、`_bridge-status.json` 04:22:06 写入，晚于旧 bridge 文件 04:15:56，故不是“源码改了但安装副本没同步”或明显的旧进程残留。
- 限制：运行中的通知消息体没有落盘，无法从会话文件直接读到出事那条 notice 的 summary；旧规则对标准 label `tba sub` 理论上能匹配。因此把匹配依据从 label 改成 job kind，并加正文兜底，消除这类文案耦合；若用户现场仍是旧代码，需重载后复验。

## 改动

### dsh-tba-bridge/index.js（源码 + 安装副本 C:\Users\user\tba\presets\dsh-tba-bridge\index.js）

- `isTbaToolServeCompletionNotice`：保留 `form==='notice'` 与 `source.kind==='tba-tool-serve'`；tool-jobs 通知改为 `summary` 以 `serve` 开头即静音（任何 `serve_*` job / label），另加 `content[0].text` 以 `background job serve-` 开头的兜底；普通 job（如 `pwsh tba sub`）仍照常唤醒。
- 守卫安装：`ctx.agents?.list?.()` 改为 `ctx.agents ?? ctx.get?.('agents')` 再 `list()`，避免注入服务与 `ctx.get` 不一致时漏装到已存在 agent。
- 两处注释同步更新为“serve_* job 一律静音”。
- 安装副本通过 SHA-256 校验与源码一致（5369f42f7eaa6343…）；profile 的 `node_modules/dsh-tba-bridge` 是指向该安装目录的 junction，无需第三份拷贝。

## 验证

1. `node --check dsh-tba-bridge/index.js` → SYNTAX_OK。
2. 从源码抽出 `isTbaToolServeCompletionNotice` 用 Node 跑 7 个用例，全部 PASS：serve tba sub 标准 summary、serve 自定义 label、仅正文 `background job serve-…`、`tba-tool-serve` 通知均静音；普通 `pwsh tba sub` 通知、`form='pending'`、普通正文均不静音。
3. 三处文件哈希一致：仓库源码 / 安装副本 / profile node_modules。未改 Rust、未部署 tba.exe。
4. 用户侧复验步骤（需先重载插件）：让当前 tba sub serve job 自然退出或 `serve_kill`，观察主会话是否被唤醒；`C:\Users\user\tba\data\_bridge-debug.jsonl` 若出现 `tba-tool-serve-completion-notice-removed` 表示兜底摘除生效，主会话不应开新轮；普通后台 job 完成仍应唤醒。

## 产物

- 修改文件：dsh-tba-bridge/index.js、C:\Users\user\tba\presets\dsh-tba-bridge\index.js
- 本报告：docs/serve-wake-filter-fix-report.md
