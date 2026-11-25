# a3: 修复方案与邮件源（只读查证，未改代码）

task_id: 6b0597dc36915b2a908b81db
项目: tba-cli (6ae06170a7e3251f8323ead4)
性质: 只读查证 + 方案；未改源码、未编译、未部署。

## 结论速览

1. **简报仍在写备注 + bridge 注入**：`write_subagent_brief()` 把约数 KB 的全文覆盖写进任务 note，bridge 用 `tba get report <task_id>` 读回拼到 prompt 前。推荐保留通道、砍掉重复段（见 §1）。
2. **tagged dispatch 不建 lead task**：`tba sub <id> --tag aN` 分支只打 tag + 写 brief + 打印 DISPATCH，无任何 bind/ensure；裸 `tba sub` 才有 `bind_lead_task_id()`。推荐在 tagged 分支调 `bind_lead_task_id()`（见 §2）。
3. **ensure_lead_for_session 是死代码**：生产 CLI 零调用，只有测试直接调；两个私有 helper 也只服务它。推荐删除并复用 `bind_lead_task_id()`（见 §3）。
4. **子代理每次完成都发邮件**：唯一发信点是 `ops.rs:3254 notify_by_mail()`，由每次 `tba ask`（含 `--done --text` 报告）无差别触发；config `mail_on_ask` 默认 true。修法见 §4。

---

## §1 简报仍写备注 / bridge 注入

### 现状（源码证据）
- cmds.rs:392-410 `write_subagent_brief()`：读现有 note 当 body → `subagent_brief()` 拼装 → `ctx.write_task_note()` 覆盖写。
- cmds.rs:2096-2098：tagged dispatch 调用它，stdout 只 `DISPATCH aN <task_id>`。
- ops.rs:4315-4363 `subagent_brief()` 拼装内容，含：任务头、task_id/项目、`LEAD_STATE_RULE`（4343）、任务正文、`prompt_head()`（4354 项目上下文/能力/skill 索引）、`subagent_workflow_text()`（4355）、主代理一行指路 + **又一遍 `LEAD_STATE_RULE`（4360）**。
- ops.rs:1038-1053：note 是单槽覆盖位，简报与交付报告共用；get report / bridge 读最新一段。
- cmds.rs:1166-1178 `get_report()` 直接读该 note。
- dsh-tba-bridge/index.js:82-125 `parseDispatchTaskId()` 认 prompt 首行 DISPATCH；`readBriefFromNote()` spawn `tba get report`（空备注 → no-brief）。
- index.js:169-170 `DELEGATION_DENY`：无 task_id 或备注为空直接 deny 派活。
- index.js:599-612 `tools/pre-execute` 强制 DISPATCH 行 + 非空备注；614-622 `tools/execute` 把 brief 拼到 prompt 前（`brief + '\n\n' + prompt`）。
- ops.rs:4372 / 4359 简报正文仍写「简报由 bridge 从任务备注读出注入」。

### 判断
「长文完全不出现在任何地方」与现状不符；但「lead 不复述长文」已落实（stdout 只 DISPATCH）。三者是同一条通道的三段：写 note → get report 读 → bridge 注入。只改提示词无效。

### 推荐修法（A1：保留通道、砍重复，低风险）
1. ops.rs:4315-4363 `subagent_brief()`：删掉 4360 处第二份 `LEAD_STATE_RULE`（同一份规则已在 4343 出现）；把 `prompt_head()`(4354) 与 `subagent_workflow_text()`(4355) 压成「职责见 AGENTS.md 入口块 + 本任务特有约束」——这两块 DSH 已通过 AGENTS.md/系统提示词注入子代理，重复只按份计费（注释 4356-4357 已承认这点）。
2. note 里只留「任务头 + task_id + 任务正文 + 本任务特有约束」，bridge 注入量降到 1~2 KB。
3. 同步更新回归：ops.rs:8532-8560（footer 一行指路）、8571-8600（`LEAD_STATE_RULE` 断言）、cmds.rs:3143-3152（简报自包含断言）。
4. bridge 侧（index.js:599-622、169-170、84-125）与 `write_subagent_brief` 调用点（cmds.rs:2096）**不动** → 不会触发 DELEGATION_DENY，子代理仍拿得到正文。

### 备选（A2：长文彻底不进 note/注入）——需先定替代通道
- 删除 cmds.rs:2096-2098 的 `write_subagent_brief()` 调用 + index.js:599-622 注入 + `DELEGATION_DENY` 硬门禁；但子代理就没了任务正文。
- 必须补新通道：例如 dispatch 时把 brief 落到 `data/briefs/<task_id>.md`，DISPATCH 行尾带文件路径，bridge 改成读该文件；或把正文直接写进 prompt（与「prompt 只贴一行」短协议冲突，不推荐）。
- 风险：pre-execute 的 deny 门禁一撤，忘给 task_id 的裸 subagent 调用会静默放行；要保留门禁但换成校验 brief 文件存在。

---

## §2 tagged dispatch 不建 lead task

### 现状（源码证据）
- cmds.rs:2089-2100：tagged 分支只 `apply_agent_tag_reuse()` → `write_subagent_brief()` → `println!("DISPATCH {} {}")`；**无** bind_lead_task_id / ensure_lead_for_session / lead_start。
- cmds.rs:518-567 `subagent_watch()`：裸 `tba sub` 启动在 561 调 `bind_lead_task_id(store, project_id)`，失败只警告、监听继续。
- ops.rs:2532-2584 `bind_lead_task_id()`：查 `data/lead-sessions/<session>.tasks.json[project_id]`，命中直接 `(id,false)`（**不校验远端任务是否还在**）；未命中 `start()` 建任务并写绑定。
- 其它建 lead 入口：aggregator.rs:561（回 9 汇总）、ops.rs:2461（`task new` 建子任务挂 parentTaskId）、cmds.rs:2262-2290（`lead start`）、ops.rs:3462-3464（`lead_report` 兜底）。

### 推荐修法
在 cmds.rs:2096 `write_subagent_brief()` 之前插一句（best-effort，失败只 eprintln，不能挡住 DISPATCH 回执）：

```rust
if let Err(e) = bind_lead_task_id(&store, &claim.project_id) {
    eprintln!("tba sub：绑定 lead 任务失败（继续派活）：{e}");
}
```

理由：`bind_lead_task_id` 是生产唯一在用的实现，写 session→task 绑定文件，天然幂等；`ensure_lead_for_session` 没有这层绑定，且与它重复。

配套（可选但建议）：给 `bind_lead_task_id` 的命中分支加一次远端存在性校验（`ctx.task_info(&id)` 失败则清掉 json 里的旧 id 重建），否则旧绑定会让「已删项目/已删任务」永远复用死 id。

验证：单测直接跑 tagged 分支（或提取 `dispatch_with_tag(store, claim, tag)` 供测试调用），断言 `data/lead-sessions/<session>.tasks.json` 有该 project 的 task_id、远端 `lead:` 任务存在；再断言同会话第二次派活复用同一 id、不新建。现有 cmds.rs:3186-3217 的 `sub_startup_and_tagged_dispatch_both_ensure_lead` 是在测试里直接调函数，**没有走 CLI 分支**，证明不了这件事，应改写或重命名。

---

## §3 ensure_lead_for_session 死代码

### 现状（源码证据）
- 定义：ops.rs:3424-3452。
- 生产调用：0（全仓 grep 仅定义 + 测试）。
- 测试引用：cmds.rs:3188/3197/3209；ops.rs:7342/7354/7370。
- 只被它使用的私有 helper：`active_leads_in_workspace`(3403-3409)、`archive_stale_leads`(3413-3422)。
- `find_active_lead`(3395-3400) **不能一起删**：仍被 `lead_start`(3357) 和 `lead_report`(3462) 使用。
- 行为差异：`ensure_lead_for_session` 归档旧会话 lead 靠 `close_claim()` 直接改 task，不写 lead-sessions 绑定，也不给子任务挂 parentTaskId；`bind_lead_task_id` 才写绑定（`task new` 靠它挂父子）。

### 推荐修法
1. 删除 ops.rs:3402-3452（`active_leads_in_workspace` / `archive_stale_leads` / `ensure_lead_for_session`），保留 `find_active_lead`。
2. 按 §2 在 tagged 分支调 `bind_lead_task_id`；两个 helper 提供的「归档旧 lead」能力若仍需要，挪进 `bind_lead_task_id` 的新建分支（与 `clear_stale_task_state` 同处，ops.rs:2553），别再保留一条平行路径。
3. 改写测试：cmds.rs:3186-3217、ops.rs:7335-7361、ops.rs:7364-7379 里对 `ensure_lead_for_session` 的断言改成对 `bind_lead_task_id` + `find_active_lead` 的断言；`lead_state_machine_matches_documented_rule`(7364) 的「sub 建 lead 初始进行中」要改由 `bind_lead_task_id` 建 lead 来验证。
4. 全仓 grep `ensure_lead_for_session` 归零。

---

## §4 子代理每次完成都发邮件 —— 定位与修法

### 唯一发信调用链（精确）
```
tba ask <id> --done --text "报告"
  → main.rs:310-330  Cmd::Ask { done, text, .. }
  → cmds.rs:2212-2213  q = DONE_QUESTION
  → cmds.rs:2236  ask_with_report(store, claim_id, &q, text.as_deref())
  → ops.rs:3140-3268  ask_with_report：
       3190-3192  report 覆写 note
       3254  notify_by_mail(store, &ctx.tb.cfg, &claim, q, &claim.last_note, &unfin_suffix)   ★发信点
       3264  sync_reply_field（同一正文镜像到「待回复」字段，不发信）
  → ops.rs:3741-3766  notify_by_mail：
       3750  if !cfg.mail_on_ask { return Ok(()) }
       3753  if !can_send(cfg) { Err }
       3756-3759  mail_subject/mail_body → crate::mail::send()   ★真正 SMTP 发送
```
其它到达同一发信点的路径（都是 `ask_with_report` 的下游）：
- `lead_report`：ops.rs:3470 `ask(lead, DONE_QUESTION)` → 每次 lead 汇报也发信（cmds.rs:2313 文案「邮件已发」）。
- `wait --once` 自愈：ops.rs:4426-4438 `ask(DONE_QUESTION)`。
- `resend_mail`：ops.rs:3642-3657 → 3656 `notify_by_mail`（手动 `tba mail resend`，预期发信）。
- 直接 `mail::send` 只有 mail test(cmds.rs:2492) 和 GUI(ui.rs:2820)，非自动路径。
- aggregator.rs:289-292 的 `notify` 只写 events + wake 文件，**不发邮件**。

### 为什么「每次完成都发」
1. 子代理简报 ops.rs:4375 步骤 3 明写：干完用 `ask <id> --done --text "报告正文"` 写备注；ops.rs:4376 步骤 4 又写：交回确认 `ask <id> --done`（发邮件+转已解决）。
2. `ask_with_report` 对 q 不做区分：`is_done = q == DONE_QUESTION`(3178) 只用来选目标 stage 和标题 fin: 标记（3167-3179），**不参与是否发信的判断**。
3. `notify_by_mail` 的唯一开关是 config `mail_on_ask`（config.rs:289-292，default `true`；config.rs:352）。关掉它会把真正的 `ask -q` 提问邮件一起关掉，达不到「只有 ask 发」。

=> 所以每个子代理完成至少触发一次 `ask --done --text` 邮件，多数还叠加步骤 4 的 `ask --done` 邮件。

### 推荐修法（B1：给 ask 加静默开关，协议文案同步）
目标语义：**报告/完成不写信；只有真正向用户提问（`ask -q`）写信。**

1. main.rs Cmd::Ask（310-330）新增 `#[arg(long)] silent: bool`（或 `no_mail`），默认 false。
2. `ask_with_report` 增加参数 `send_mail: bool`（或内部从新 flag 取），把 ops.rs:3254 改成：
   ```rust
   if send_mail {
       if let Err(e) = notify_by_mail(...) { eprintln!(...); }
   }
   ```
   `sync_reply_field`(3264) **保留**：Teambition「待回复」字段仍要有问题/报告正文，手机端照常看得到；也不影响回数字解析。
3. 对外 API 兼容：现有 `ask()`(3135-3137) 继续用 `send_mail=true`，不影响 lead_report / wait 自愈 / 外部调用。
4. 子代理文案改成静默完成：
   - ops.rs:4375 步骤 3 → `ask <id> --done --silent --text "报告正文"`；
   - ops.rs:4376 步骤 4 交回确认 → `ask <id> --done --silent`（或干脆让 lead 收口，子代理不再自己发 `--done`）；`ask -q` 分支不加 silent，**仍发信**。
5. 同步所有重复文案：ops.rs:5807-5808（workflow_text_zh）、ops.rs:6492（workflow 英文片段）、ops.rs:6401-6407（ENTRY_BODY/AGENTS.md 自动块）、AGENTS.md 本体（v0.2.87 版本指纹要 bump 才会刷新）。回归断言 ops.rs:7936、8481-8509 里「发邮件」字样按新语义改。
6. 单测：给 `ask_with_report` 加 `send_mail=false` 用例——断言 note 写入 + stage → STAGE_DONE + `待回复` 字段有正文，且 `can_send` 为真时 `mail::send` 未被调用（用 test stub 计数）；`send_mail=true` 的 `ask -q` 仍发信。

### 备选（B2：不加 flag，按问题类型判断）
在 ops.rs:3254 改成 `if q != DONE_QUESTION { notify_by_mail(...) }`；再在 `lead_report`(3470 后) 显式补一次发信，保住 lead 汇报邮件。
- 优点：改动点少，不用动 CLI 结构。
- 缺点：全局改变 `ask --done` 语义（wait 自愈也不再发信）；「交回确认」这类用户该收到的完成通知也没了；不如 B1 可表达「这是报告还是提问」。

### 需要 lead 向用户确认的一点
「只有子代理 ask 时才发」中的 ask 是指 **(a) 仅 `ask -q` 向用户提问**，还是 **(b) 子代理的 `ask` 命令整体（含 `--done`）而 lead report 不发**？本文按 (a) 给方案。若选 (b)，B1 只需把 silent 默认值/文案反过来调整，发信点仍是 ops.rs:3254。

---

## 改动函数清单（本次无代码改动）
阅读并定位：`write_subagent_brief`、`subagent_brief`、`subagent_workflow_text`、`ask_with_report`、`notify_by_mail`、`resend_mail`、`lead_report`、`bind_lead_task_id`、`ensure_lead_for_session`、`apply_agent_tag_reuse`、`get_report`、`append_note`、`finish`；bridge：`parseDispatchTaskId`、`readBriefFromNote`、`tools/pre-execute`、`tools/execute` 钩子。

## 验证（末 5 行）
- 静态：全仓 grep `ensure_lead_for_session`（生产 0 调用）、`notify_by_mail`（发信唯一汇聚点）、`mail::send`（3 处，2 处手动）、`write_subagent_brief`（1 处生产调用）、`bind_lead_task_id`（3 处生产调用），按行段 read 核对调用链。
- 与 docs/a2-brief-leadtask-audit.md 的结论交叉核对一致（简报通道、tagged 不建 lead、死代码三点）。
- 本次无代码改动，未跑 cargo build/test；编译验证留给实施方（MSVC 环境）。
- 方案可直接由上述 file:line 证据支撑；§4 末的语义选择需用户拍板。
