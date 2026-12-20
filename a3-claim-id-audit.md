# a3: claim_id 使用审计（只分析，未改代码）

## 结论先行

**最大杠杆**：生产路径新建 Claim 时已经 `claim_id: task_id.clone()`（ops.rs:2791 / 2914），
`store::new_id()` 已无调用者。也就是说**新台账里 claim_id == task_id，两套 ID 只是历史遗留**。
不需要"把 claim_id 改名成 task_id"，而是删掉那个不再产生新值的并行字段。

本地台账真正不可替代的是 `Claim` 承载的**状态与本地元信息**
（state / note=aN / last_note / ask_at / agent / cwd / stage_*），不是 ID 本身。

---

## A 类：可删 / 可纯改名（ID 值已是 task_id，或已是死代码）

| 文件 | 行号 | 当前用途 | 归类 | 理由 |
|---|---|---|---|---|
| store.rs | 132-145 | `new_id(prefix)` 生成 `clm-xxx` | A | 全仓无调用者，a2 报的 dead_code warning 之一，直接删 |
| events.rs | 21 | `Event.claim_id` 字段 | A | 注释自认"值就是 task_id，历史 clm- 只读兼容"；字段名改 task_id + serde alias 兼容 jsonl |
| events.rs | 47-50, 82-85 | append/recent 的 claim_id 参数 | A | 传的就是 task_id（aggregator.rs:294 notify 同时传 claim_id 和 task_id，events 侧收的是 task_id） |
| ops.rs | 63-64, 125 | `write_wake_request` / `post_wake_request` 首参名 claim_id | A | 调用点传的全是 task_id（aggregator.rs:295/580/602/617/624），纯参数改名 |
| ops.rs | 100-180 | wake_payload / wake_session_id / wake_role | A | 已按 task_id 查 task-state.json 与角色，参数名是历史残留 |
| ops.rs | 2779, 2902 | `claim_id: task_id.clone()` | A | 两个 ID 相等——删掉 claim_id 字段、get_claim 按 task_id 索引即可 |
| mcp_server.rs | 18-20 | `arg_str(args,"task_id").or_else(... "claim_id")` | A | 老脚本只读兼容，对外已全 task_id，可删 fallback |
| cmds.rs | 189-205 | `display_task_id` / `resolve_claim_arg` 里"反解 claim_id" | A（部分） | 新台账两 ID 相等时反解是空操作；仅历史 `clm-` 记录需要，可加迁移后删 |
| mail.rs | 897, 943, 1349, 1360 | 注释/测试里的 `<claim_id>` 占位符 | A | 纯文案，marker 主体已是 `[TB task_id]`（aggregator.rs:306-310） |
| ui.rs | 3331 | 文案检查清单里的 "claim_id" | A | 测试字符串，随主逻辑改 |
| ops.rs | 4837, 4886 | `beat()` / `sweep()` 空实现 | A | 已停用（只回读/空返回），保留签名给旧调用方；可删调用点后移除 |

**A 类能否一次删干净**：字段名/参数名/死代码可以，但 `events.jsonl` 历史行、
`mail/<id>.task` / `waits/<id>.wait` 文件名、`lead-sessions/*.json` 里的 claim_id 键
需要 serde alias / 兼容读取，不能裸改格式——这部分归 C。

---

## B 类：必须保留 Claim 台账（本地状态，Teambition 没有）

| 文件 | 行号 | 当前用途 | 归类 | 理由 |
|---|---|---|---|---|
| ops.rs | 3153-3330 | ask / ask_with_report / append_note | B | 依赖 `state` 活动判断、`ask_at` baseline、`last_note` 报告正文 |
| ops.rs | 3547-3585 | `lead_finalize_peers` | B | 按 `agent`（lead 同会话）或 `note`（aN tag）批量收尾，远端任务无此索引 |
| ops.rs | 4282-4355 | apply_agent_tag / find_active_claim_by_tag / reuse | B | aN 标记写在 `claim.note`，同 tag 去重合并靠它 |
| ops.rs | 3318-3340, 3526-3527 | append_note / lead_report | B | `last_note` 是"本次交付正文"，ask 发信只带这段 |
| ops.rs | 4444-4815 | `wait()` 常驻监听循环 | B | `question_wait_baseline` 靠 `ask_at` 过滤提问后评论；wait_touch 刷"我在等" |
| ops.rs | 1831-2050 | finish / close_claim / upgrade_done_to_closed | B | 本地生命周期 state 与 Teambition 阶段刻意分离（阶段可对应多个台账态） |
| ops.rs | 4866-4885 | release | B | `is_active()` 判断 + state 写回 released |
| ops.rs | 3813-3865 | resume | B | 把 waiting 推回 running，更新 ask_at/wait 时间戳 |
| aggregator.rs | 631-667 | `dispatch_reply` | B | 回 1 联动用 state/task_name/note，需 `get_claim` |
| aggregator.rs | 178, 197 | cursors 按 `c.claim_id` 去重评论 | B（可改用 task_id） | 只是去重键，台账其他状态仍必需；此单点可换 task_id |
| store.rs | 63-90, 241-285, 335-420 | Claim::is_active/is_running + patch_claim/get_claim/wait_touch/wait_drop/wait_age | B | 全部本地状态读写入口，删台账即无状态可存 |

**B 类结论**：`Claim` 结构整体不能删。可删的只是它的 ID 字段，不是它本身。

---

## C 类：边界 / 需用户拍板（可改但改动大或有语义风险）

| 文件 | 行号 | 当前用途 | 归类 | 理由 |
|---|---|---|---|---|
| store.rs | 9-30, 335-420 | `Claim.claim_id` 主键 + 所有 get/patch/wait_* 签名 | C | 全仓 ~200 处签名/调用；改成 task_id 是一致性重构，非"删逻辑" |
| ops.rs | 1910-1943 | `mail/<claim_id>.task` marker 映射 | C | 文件路径迁移：旧 `clm-...` 文件要兼容读，否则 claimless 回 1 失效 |
| ops.rs | 403-418 | `waits/<id>.wait` / `.session` | C | 同上，等待标记文件名 |
| ops.rs | 3345-3395 | `lead-sessions/<sid>.json` 存 claim_id + task_id | C | 双 ID 并存；可只留 task_id，但要兼容旧 json |
| aggregator.rs | 262-281 | `addtask-pending/<claim_id>.json` | C | 文件路径，同上 |
| aggregator.rs | 293-295 | `notify(store, claim_id, task_id, ...)` | C | 一个函数收两个 ID，events 侧实际存 task_id——是两套 ID 混用的主干，需先统一 |
| aggregator.rs | 754, 774-806 | 测试里 `clm-claimless-*` 硬编码 | C | 兼容用例，迁移时保留 |
| cmds.rs | 2243-2295 | ask 入口 resolve_claim_arg | C | 对外已是 task_id，反解只在历史 `clm-` 记录上有意义；需决定历史兼容期 |

---

## 汇总

- **A 类**：11 组（new_id、events 字段、wake 参数、双 ID 赋值、MCP 兼容、mail/ui 文案、beat/sweep 死代码）——可直接删/改名
- **B 类**：11 组——`Claim` 台账必须保留，删的是 ID 不是台账
- **C 类**：8 组——主键签名 + 4 类持久化文件路径，需迁移策略

**一句话**：真正"根本不需要 claim"的地方很少——只有 `new_id()`、重复的第二 ID 字段、
以及一批名字叫 claim_id 实际装 task_id 的参数。台账本身承载的状态删不掉。
建议顺序：先删 A 类死代码 + 纯改名 → 再评估 C 类持久化迁移 → B 类不动。

（统计口径：按使用簇分组，非逐行；全仓 ~300 处 claim_id 引用中，测试断言约占 1/3，随主逻辑改。）
