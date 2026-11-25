# a2 查证：简报/长文机制 与 tba sub 未自动建 lead task

task_id: 6b059623e74cbbae6651cecc
项目: tba-cli (6ae06170a7e3251f8323ead4)
性质: 只读查证；未改源码、未编译、未部署。

## 1. 结论速览

1. 用户说的「tba sub --tag aN 写简报已明确不用」= lead 不再把简报/长文写进 subagent prompt，也不再复述；stdout 只剩 `DISPATCH aN <task_id>`。**这条已落实**。
2. 但「长文现在不塞任何地方」与当前实现**不符**：`tba sub <id> --tag aN` 仍调用 `write_subagent_brief()` 把完整简报（任务正文 + 项目上下文 + 短协议，约数 KB）覆盖写进任务备注；DSH bridge 仍用 `tba get report <task_id>` 读回这段备注，并以 `brief + '\n\n' + prompt` 注入 subagent。长文只是从 prompt 挪到备注再注入，并未消失。
3. `tba sub <id> --tag aN` **不会**在 Teambition 自动建 lead task。它只打 tag、写备注、打印 DISPATCH。生产代码里 `ensure_lead_for_session()` 只被测试直接调用，CLI 路径从未调用。
4. 裸 `tba sub` 会通过 `bind_lead_task_id()` 尝试建/复用 lead task；若 `data/lead-sessions/<session>.tasks.json` 已有该项目的 task_id，就直接复用旧 id，不校验远端任务是否还在，也不会新建。这是「裸 sub 也没建出 lead task」的最常见原因；其次是 `start()` 的同名活动 claim 幂等复用，或建任务失败只打警告不中断。

## 2. 简报 / 长文实际链路（源码证据）

- `src/cmds.rs:2094-2100`：tagged dispatch 路径固定 `println!("DISPATCH {} {}", tag, claim.task_id)`；注释明说「简报由 bridge 从任务备注读出注入，不复述、不读全文」。stdout 不再输出简报。
- `src/cmds.rs:392-409`：`write_subagent_brief()` 仍在被调用：读现有备注当 body → `subagent_brief()` 拼装 → `ctx.write_task_note()` 覆盖写入。
- `src/ops.rs:4315-4362`：`subagent_brief()` 拼接「任务简报头 + task_id/项目 + LEAD_STATE_RULE + 任务正文 + prompt_head（项目上下文/能力/skill 索引）+ subagent_workflow_text + 主代理一行指路」。这就是仍在写入的长文。
- `src/ops.rs:1038-1053`：备注是单槽，简报和交付报告共用同一条 note，后写覆盖前写；`src/cmds.rs:1166-1177`：`tba get report` 直接读该 note。
- `dsh-tba-bridge/index.js:82-125`：`parseDispatchTaskId()` 只认 prompt 首行 `DISPATCH aN <task_id>`；`readBriefFromNote()` spawn `tba get report <task_id>` 读备注。
- `dsh-tba-bridge/index.js:599-612`：`tools/pre-execute` 对 subagent/subagent_fork 强制要求 DISPATCH 行 + 非空备注，否则 deny（`DELEGATION_DENY` 见 :169-170）。
- `dsh-tba-bridge/index.js:614-622`：`tools/execute` 把读到的 brief 拼到 prompt 前面（`prompt ? brief + '\n\n' + prompt : brief`）。
=> 当前真实机制：lead 只传 DISPATCH 一行；长文由 CLI 写进任务备注、bridge 读出再注入。**不是「不塞任何地方」，而是「不在 lead prompt 里塞，塞进任务备注并注入子代理」**。

## 3. 系统提示词 / AGENTS.md 核对

- `dsh-tba-preset/tba-delegation-rule.js:14-22`：常驻系统提示词只有一行 `Lead: user liaison...All reports/ask/final rep: tba lead report <content>`，并指向 AGENTS.md / subagent brief；没有要求 lead 写长简报。
- `AGENTS.md:1-13`（v0.2.87）：短协议明写「派活只跑 `tba sub <task_id> --tag aN`，stdout 只认一行 DISPATCH；调 subagent 时 prompt 只贴这行回执，简报由 bridge 注入，不复述、不读全文」。没有 `lead start` 规则。
- `src/ops.rs:6399-6407` 的 `ENTRY_BODY` 与上面 AGENTS.md 一致，提示词层已落实用户纠正。
- 过时文档：`docs/tba-sub-prompt-fix-report.md:12` 仍写「lead单独一个task / 首次派子代理前先 lead start」；`docs/流程图.md:134-148` 仍写裸 sub「领任务、写 dispatch、发 task-ready wake」。两者与当前代码/AGENTS.md 不一致，属于历史文档，未改。

## 4. lead task 到底谁建（源码证据）

- `src/ops.rs:3424-3452`：`ensure_lead_for_session()` 定义存在（建 lead 并归档旧会话 lead），但全仓 grep 只有定义和 `src/cmds.rs:3187-3217`、`src/ops.rs:7342-7370` 等测试引用，**生产 CLI 路径零调用**。测试函数名 `sub_startup_and_tagged_dispatch_both_ensure_lead` 是测试内直接调该函数，并不能证明 CLI 两条路径都会 ensure。
- 裸 `tba sub`：`src/cmds.rs:518-567` 启动时调用 `bind_lead_task_id(store, project_id)`；`src/ops.rs:2535-2584` 先查 `data/lead-sessions/<session>.tasks.json[project_id]`，命中就直接 `(id, false)` 返回（不查远端是否存在）；未命中才 `start()` 建远端任务并写绑定。失败只 `eprintln` 警告，监听继续。
- tagged dispatch：`src/cmds.rs:2050-2105` 只做 `parse_task_ref` → 查本地活动 claim → `apply_agent_tag_reuse()` → `write_subagent_brief()` → 打印 DISPATCH。**没有 bind_lead_task_id / ensure_lead_for_session / lead_start**，所以不会建 lead task。
- 其它会建 lead task 的入口：`src/aggregator.rs:561`（用户回 9 汇总时 bind）、`src/ops.rs:2461`（`tba task new` 建子任务时 bind）、`src/cmds.rs:2262-2290`（`tba lead start`）、`src/ops.rs:3462-3464`（`lead_report` 找不到活动 lead 时兜底建）。
- `start()` 确实会建远端 Teambition 任务：`src/ops.rs:2817-2824` → `start_with_parent()`（:2828-）→ `Ctx::create_task*()`（`src/ops.rs:920-`）。

=> 原因归纳：短协议把「建 lead task」从派活路径里拿掉了。用户看到 tagged dispatch 不建 lead task 是预期行为；若裸 sub 也没建，优先查 `C:\Users\user\tba\data\lead-sessions\*.tasks.json` 是否已有旧绑定（命中即复用），其次看启动时 stderr 是否有「绑定 lead 任务失败」或 `start()` 的同名复用/建任务失败。

## 5. 与用户纠正的差异 / 建议（未执行）

- 若用户目标只是「lead 不复述长文」：现状已符合，无需改代码。
- 若用户目标是「长文完全不出现在任何地方（含任务备注和子代理 prompt）」：必须改 `src/cmds.rs:2096-2098` 去掉/改写 `write_subagent_brief()`，并改 `dsh-tba-bridge/index.js:599-620` 的 brief 读取与注入（否则会触发 DELEGATION_DENY 或子代理拿不到正文）。仅改提示词无效。
- 若用户要求 tagged dispatch 也自动建 lead task：需在 `src/cmds.rs` tagged 分支显式调用 `ensure_lead_for_session()` 或 `bind_lead_task_id()`；当前 `ensure_lead_for_session()` 是未接线的死代码。

## 6. 验证方式

- 静态：ripgrep 全仓 grep `ensure_lead_for_session` / `bind_lead_task_id` / `write_subagent_brief` / `DISPATCH` / `简报`，按行段 read 核对调用链；`tba sub --help` 输出与短协议一致。
- 未跑 cargo build/test：本次无代码改动；不需要编译验证。
