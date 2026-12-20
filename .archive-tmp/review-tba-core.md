# tba 后台监听架构（按 lead 指令中止深入审查后的简要说明）

说明：用户已把问题改为“解释后台监听架构”，本审查不再做产品级 P0/P1/P2 判定。以下基于本轮已读的 git diff hunk 位置和 `.archive-tmp` 报告；报告结论只作线索，未逐条重新跑端到端验证。

## 架构

1. **后台监听不是一个短命 shell 命令。** CLI 侧 `tba sub` 本身是常驻循环（`src/cmds.rs:387-473` 附近的 `subagent_watch`）：按工作区 + agent key 加锁、检查 PID、轮询任务/回复、打印事件，空闲时 sleep 后继续。数据根来自 `src/config.rs`/store 配置；锁文件为 `<data>/sub/<key>.lock` 与 `.pid`，用 OS 文件锁而非只靠文件是否存在（`src/store.rs` 的 `try_lock_path`；`src/cmds.rs:372-61` diff 引入 `acquire_sub_lock` 的有界重试）。

2. **“后台”由 DSH 的 job 容器提供。** 在 DSH 会话里必须用 `tools.serve_start()` 启动，实际命令是 `tba sub`，label 是 `tba sub`。插件 `dsh-tba-preset/tba-tool-serve.js` 通过 `ctx.jobs.start({ kind: "serve", label: "tba sub", owner, ... })` 创建 long-running serve job；用 `serve_list/serve_output/serve_kill` 管理。不能用普通 `job_*` 或 `ps run_in_background` 启监听，否则会走普通 background job 的完成唤醒路径。报告 `.archive-tmp/fix-serve.md` 记录 job 改为 owned，避免依赖 global job controller；`fix-listener-v2.md` 记录输出 kind 从 "background" 改为 "serve"。

3. **真正唤醒代理的不是 job 完成通知。** `tba sub` 轮询到任务就绪/用户回复时，写 dispatch 文件并通过 bridge 的 HTTP wake 注入会话；bridge（`dsh-tba-bridge/index.js`）负责把这类业务事件投递给 agent。serve job 结束时的 tool-jobs completion notice 被 bridge 精确过滤，避免“后台任务完成”把主会话误唤醒；其他普通 job 的 completion 不受影响（`diag-serve.md`、`fix-serve.md`、`tests/bridge-killed-notice.test.mjs`）。

4. **生命周期语义。** `serve_start` 返回的是一个一直 running 的监听容器；只要 `serve_list` 仍显示 running，就不应再挂第二条监听。停止用 `serve_kill`，随后完成通知按设计被静音。CLI 侧重复启动由 per-workspace/agent 文件锁 + PID 旧进程识别兜底；抢锁失败有短重试处理“第一个子进程还没写 PID”的竞态（`diag-listener.md`、`fix-listener-v2.md`）。

## 已发现但本轮不展开的关键风险

- **部署链未被当前证据闭环。** `diag-serve.md` 记录当前已安装 exe / preset 曾落后于源码；`fix-serve.md` 声称修复 bundle 打包并在 worktree 构建通过，但明确未部署、未重启 DSH。当前只看到 `cargo-test-v0.2.78.log` / `cargo-build-v0.2.78.log` 显示本地 234 测试通过和 release 构建成功，不能据此断言线上目录已更新。
- **完成通知过滤依赖字符串契约。** bridge 按 `source.kind`、`form` 和 summary/label 文本识别 tba sub 完成通知；`tests/bridge-killed-notice.test.mjs` 覆盖当前文本，但改 label/render/文案时容易漏改。
- **抢锁竞态只有单元验证。** `diag-listener.md` 观察到真实并发启动下“锁被占、无有效 PID”；`fix-listener-v2.md` 报告新增有界重试并通过单测，但本轮没有新的端到端会话证据。
- **变更归属无法完全区分。** 当前 git diff 很大且存在会话前未提交改动；仅凭 `git status --short` / `git diff --stat` / 报告，无法把每一行都准确归到本次会话，故不再给产品级发布判定。

REPORT=D:\dev\mcp\.archive-tmp\review-tba-core.md; claim=none; status=ok