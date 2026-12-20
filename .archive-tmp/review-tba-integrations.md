# TBA 后台监听架构速览与已确认问题

> 按 lead 指令已停止深入产品级审查。本文件只基于已读源码给出架构说明与少量已确认问题；未对一键安装、锁竞态、测试覆盖、备份残留做完整核验，不给出原定的发布判定。

## 后台监听架构（已验证）

1. **监听入口**：`dsh-tba-preset/tba-tool-serve.js:148-196` 注册 `serve_start`。它取 `exec.agent.id` 作为 owner，用 `workingDirectory.ensure` 确定 cwd，调用 `sandboxPolicy.resolve(...)` 得到策略，再以 `ctx.shell.resolve({command:'tba sub', onExpiry:'none', sandboxPolicy})` 启动长驻进程。进程由 `ctx.jobs.start({kind:'serve', label:'tba sub', owner, toolCall, output, run})` 纳管；`serveJobs` map 保存 jobId→owner 作为授权边界。
2. **管理工具**：`tba-tool-serve.js:198-298` 提供 `serve_list/serve_output/serve_kill`。list 以 owner 过滤；output 支持 wait、timeout 与输出读取；kill 通过 `ctx.jobs.kill` 请求取消，并记录 `killedByModel`。
3. **唤醒桥**：`dsh-tba-bridge/index.js:145` 注册精确路由 `/tba-bridge/wake`，`index.js:334-352` 校验 loopback、POST、JSON content-type、token 与 body 大小；`deliver()` (`index.js:43-80`) 优先 `agents.get(sessionId)` 后 `steer/send`，活动实例不存在时走 `subagents.listDescendants/sendMessage` 冷恢复，最终失败才回退活跃 root。
4. **噪音抑制与派活约束**：`index.js:200-230` 只静音 `source.kind==='tba-tool-serve'` 或 `tool-jobs` 的 `serve tba sub [status:` 完成通知；`index.js:363-380` 在 `subagent/subagent_fork` 前强制消费 dispatch 文件并注入 brief；`index.js:383-394` 把 root 最终 assistant 文本镜像给 tba。
5. **UI 呈现**：`dsh-tba-preset/client.js:424-501` 注册 `conversation.session.header.actions` slot，把 `kind==='serve'` 或 label 含 `tba sub` 的 job 归为 listener，与普通 job 分开计数、展开输出、二次确认停止；`dsh-tba-preset/package.json:16-25` 声明 client 注入，`cordis.patch.yml:228-231` 插入 client bundle 行。
6. **预设挂载**：`dsh-tba-preset/cordis.patch.yml:63-64` 在 tba 模式挂 `tba-tool-serve`，`cordis.patch.yml:169-170` 在 tbaptc 模式同样挂载；`cordis.patch.yml:33-34`、`143-144` 挂常驻派活规则。

## 已确认问题

### P1

1. **bridge 版本元数据不一致**
   - 证据：`dsh-tba-bridge/package.json:3` 为 `0.1.1`；`dsh-tba-bridge/catalog/dsh-plugin.json:6` 仍为 `0.1.0`。
   - 影响：插件目录/市场或升级检测可能显示旧版本，和一键安装写入的 bundle 版本不一致。
   - 建议：把 catalog 版本同步到 `0.1.1`，并在发版检查里加一致性断言。
   - 状态：已验证（文件直读）。

2. **bridge README 与实现不同步**
   - 证据：`dsh-tba-bridge/README.md:7-13` 仍描述“每 2 秒轮询 wakes 文件”；实现已是 HTTP exact route（`dsh-tba-bridge/index.js:2-5`、`145`、`354-361`）。
   - 影响：安装/排障会按过时路径找轮询目录，误判 bridge 未工作。
   - 建议：更新 README 为 token + loopback + POST `/tba-bridge/wake`，并说明 dispatch、lead-mirror、静音规则。
   - 状态：已验证（文件直读）。

### P2

3. **诊断日志默认持续落盘**
   - 证据：`dsh-tba-bridge/index.js:253-264` 每次 `diag()` 覆盖 `_bridge-status.json` 并追加 `_bridge-debug.jsonl`；`index.js:55-65`、`308-330` 等多处高频调用。
   - 影响：长驻监听可能持续产生调试文件，没有开关或轮转。
   - 建议：加 debug 开关/环境变量，必要时限制文件大小或只保留环形状态。
   - 状态：已验证（文件直读）。

4. **`killedByModel` 写入后未读取**
   - 证据：`dsh-tba-preset/tba-tool-serve.js:131` 声明，`291` 写入；后续 `serve_output`/`serve_kill` 未用它判断。
   - 影响：疑似遗留状态，增加维护噪音。
   - 建议：若不需要则删除；若要区分模型 Kill，应在输出/渲染或完成通知中使用。
   - 状态：已验证（文件直读）。

## 未验证（停止深入审查前未读完）

- `src/preset_install.rs` 是否写齐 preset/bridge/client/delegation/serve 等所有文件，以及裸包 Loader entry 是否与 package.json exports 完全匹配。
- `tests/bridge-*.test.mjs` 是否覆盖 wake token、dispatch deny、completion silence、sandboxPolicy、kill/removed 竞态等关键路径。
- `serve_start` 的 sandboxPolicy 行为是否在目标 DSH 版本上实测；client slot 是否依赖未声明的内部规则。
- git diff 中的大量改动、`AGENTS.md.tba.bak` 与 `.archive-tmp/` 残留是否含不应发布的本机路径或临时代码。
- 原任务要求的“可发布/需修补后发布/不可发布”判定：本次因范围缩减未做。

REPORT=D:\dev\mcp\.archive-tmp\review-tba-integrations.md; claim=none; status=ok