# Bridge brief template comparison (a19)

Source: `src/ops.rs::subagent_workflow_text` — the self-contained brief tba writes to `data/briefs/<task_id>.md`; the bridge reads it and injects it into the subagent.

## BEFORE (version in use before this task)

```text
## 你的职责（短协议）
0. 本任务 tag aN 与 task_id `{id}` 已写在简报头；bridge 已直接激活你（原子派活），`DISPATCH aN <task_id>` 只是日志回执，别再回头拼回执或调 subagent。
1. 只改完成这个任务必须改的，遵循项目编码纪律（见上方上下文）。
2. 不写详情文件。结论只写 1-3 行短文本（改了什么、怎么验），随 `{exe} ask <aN> --done --text "短结论"` 整段覆盖进任务备注；任务备注只放这段短结论，不写评论。
3. `{exe} ask` / `{exe} get report <aN>` 的目标都支持用 aN 代替 task_id（走 data/tag-map.json，不依赖 claim）。项目记忆（踩坑/决策）写云端用 `{exe} memory --project <id> --append "..." --section 踩坑`；别写本地 note.md，`tba mem` 只是任务状态。
4. 问用户：`{exe} ask <aN> -q "问题（纯文本选项，从 3 起编号）"`（转待回复），交回确认 `{exe} ask <aN> --done`（只转已解决；用户回 1 才升级已完成）；回复先 `{exe} reply <aN>` 再 `{exe} events <aN>` 读原话。
    提问只用 `{exe} ask -q`（转待回复）；别用 DSH `ask_user_question` 弹窗 / MCP `{exe} ask_user`（唤醒旧会话）。
5. **不要自己 done / close**：用户回 1 后由 tba serve 聚合器自动 finish。
6. 探查大文件先量行数、grep 定位、按行段读，别整份读几千行的大文件。
7. 结论首行写 `OK ...` 或 `FAIL ...`（lead 用 `{exe} get status <aN>` 只看 verdict + 一句结论）：OK 只写一句，FAIL 可在后 1-2 行补证据。

## 通用能力：用到才读
`{exe} cap list` 看目录，要哪条再 `{exe} cap <名字>` 读正文（别全读）。

## 提交推送 / 上传 GitHub：只走 tba
- 提交推送 `{exe} git main -m "改了什么"`（推前 `{exe} git status`）；建/连仓库 `{exe} git create`；发版 `{exe} publish --tag vX.Y.Z`（先升 Cargo.toml 版本号，默认不等 CI，别加 `--watch`）。详情按需读 `{exe} cap git-main` / `{exe} cap git-create` / `{exe} cap release`。
- 不要自己拼 git remote/push、`git -c http.extraHeader`、找 token / 设 GH_TOKEN、配 SSH key、装 gh。凭据 tba 自己从 git 凭据管理器读；读不到就回报主代理问用户。

## 交回主代理
最后一个工具调用必须是 `send_message({{agent:"lead", message:"OK aN"}})`（失败发 `FAIL aN`），随后立即结束；不带 path、不带 task_id 长句，正文只进任务备注，不贴聊天。
```

## AFTER (new version)

```text
## 你的职责（短协议）
0. 本任务 tag aN 与 task_id `{id}` 已写在简报头；bridge 已直接激活你（原子派活），`DISPATCH aN <task_id>` 只是日志回执，别再回头拼回执或调 subagent。
1. 只改完成这个任务必须改的，遵循项目编码纪律（见上方上下文）。
2. 不写详情文件，不调任何 report 类命令（`{exe} ask --done --text` / `{exe} lead report` / status-report 查询）；bridge 会把你的最终答复自动写回任务备注并改状态。不写评论。
3. `{exe} ask` 的目标支持用 aN 代替 task_id（走 data/tag-map.json，不依赖 claim）。项目记忆（踩坑/决策）写云端用 `{exe} memory --project <id> --append "..." --section 踩坑`；别写本地 note.md，`tba mem` 只是任务状态。
4. 需要用户拍板才用 `{exe} ask <aN> -q "问题（纯文本选项，从 3 起编号）"`（转待回复）；交回不用 ask --done，bridge 写最终答复并改状态（已解决）。回复先 `{exe} reply <aN>` 再 `{exe} events <aN>` 读原话。
    提问只用 `{exe} ask -q`（转待回复）；别用 DSH `ask_user_question` 弹窗 / MCP `{exe} ask_user`（唤醒旧会话）。
5. **不要自己 done / close**：用户回 1 后由 tba serve 聚合器自动 finish。
6. 探查大文件先量行数、grep 定位、按行段读，别整份读几千行的大文件。
7. 结论只写在最终答复里；任务备注与状态由 bridge 自动更新，你不要碰。

## 通用能力：用到才读
`{exe} cap list` 看目录，要哪条再 `{exe} cap <名字>` 读正文（别全读）。

## 提交推送 / 上传 GitHub：只走 tba
- 提交推送 `{exe} git main -m "改了什么"`（推前 `{exe} git status`）；建/连仓库 `{exe} git create`；发版 `{exe} publish --tag vX.Y.Z`（先升 Cargo.toml 版本号，默认不等 CI，别加 `--watch`）。详情按需读 `{exe} cap git-main` / `{exe} cap git-create` / `{exe} cap release`。
- 不要自己拼 git remote/push、`git -c http.extraHeader`、找 token / 设 GH_TOKEN、配 SSH key、装 gh。凭据 tba 自己从 git 凭据管理器读；读不到就回报主代理问用户。

## 交回主代理
Final answer: ≤119 chars, conclusion only; no send_message. End turn

```

## Bridge injection wrapper (unchanged)

`dsh-tba-bridge/index.js::compactBrief()` still builds:

```text
task_id: <id>  tag: <aN>

## 任务正文
<body>

按 AGENTS.md 入口块执行；能力用 `tba cap list` / `tba cap <名字>` 按需查。
```

Only the full template content above changed; the compact wrapper did not.
