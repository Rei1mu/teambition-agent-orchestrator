# a3: state 砍除 + ask_at/tag 迁移 + Q3/Q4 审计（只分析，未改代码）

## 前提（用户已定）
1. Claim.state 砍掉
2. ask_at 迁到 TaskState（task_id 键，加 ask_at/tag 字段）

---

## Q3：aN tag 收尾联动能不能删？

### 现状

- **写入**：`apply_agent_tag` 把 aN 写进 `claim.note`（ops.rs:4286），同时改 Teambition 标题加 `aN:` 前缀（ops.rs:4288）；`apply_agent_tag_reuse` 靠 note 做同 tag 去重合并（ops.rs:4298-4355）
- **读取**：`lead_finalize_peers`（ops.rs:3542-3585）判断 closing 是 lead（标题 `lead:`）→ 收同 `agent` 全部；是子代理（note 首行是 aN）→ 收同 `note` tag 的
- **触发**：用户回 1 三条路径（aggregator.rs:647 / ops.rs:4619 / 4725 / 4769）+ CLI `tba done`（cmds.rs:2617）
- **parentTaskId**：子任务建在 lead 下（ops.rs:2490 `start_with_parent`），Teambition 已有父子关系

### 删了之后的行为

- 用户回 1 **只收当前任务**，子任务留在"进行中/待回复"不自动关闭
- 用户必须逐个子任务回 1，或手动在 Teambition 拖列
- `find_active_claim_by_tag` 去重合并失效：同一 aN 会建多条活动任务

### 替代机制

| 机制 | 能不能替代 note tag | 说明 |
|---|---|---|
| Teambition 标题 `aN:` 前缀 | 部分能 | `agent_tagged_title` 已写（ops.rs:4268），可从 task_name 解析 tag。但 `task_name` 目前也在 claim 里，迁移后从远端 content 读 |
| parentTaskId | 能替代"lead 收全部" | 子任务都挂在 lead 下（ops.rs:2490），回 1 时按 parentTaskId 查子任务即可，比 note tag 更结构化 |
| TaskState.tag | 能替代 note 存储 | 你已定的迁移方案，tag 从 claim.note 搬到 TaskState |

### 建议：**部分删**

1. **删 `claim.note` 作为 tag 存储** —— 迁到 TaskState.tag（已定），这块必然删
2. **保留收尾联动逻辑** —— 但改用 parentTaskId + TaskState.tag 判断：
   - lead 回 1 → 按 parentTaskId == lead task_id 查子任务收尾（比现在的 agent 匹配更准，不受"同会话"边界影响）
   - 子代理回 1 → 按 TaskState.tag 同 tag 收尾（或也按 parentTaskId 收同父兄弟）
3. **保留 `find_active_claim_by_tag` 的去重** —— 但读 TaskState.tag 而非 claim.note；否则同 aN 重复派活会建多条

**不建议全删**：联动收尾是"用户回 1 一次收全部"的核心体验，删了用户要逐条收尾，Teambition 上会留一堆"进行中"僵尸任务。

---

## Q4：note（任务备注）用途审计

| # | 写入点 | 内容 | 读取方 | 能砍? | 砍了的影响 |
|---|---|---|---|---|---|
| 1 | `task new` / `start_with_parent` 建任务 | `--text` 任务正文/简报 | `get report`（cmds.rs:1179）、bridge（待定）、用户网页看 | **保留** | 这是任务的唯一正文载体，砍了 `get report` 没东西读 |
| 2 | `ask_with_report` 交付报告+问题 | `📋 交付报告 + ❓ 需要你确认`（ops.rs:3224-3237） | 用户网页看、`get report` | **保留（简化）** | 报告必须留（用户要交回），但格式可简化为纯报告；问题部分可只写"待回复"字段 |
| 3 | `append_note` 命令 | 调用方文本（会话记录/结论） | `get report`、用户 | **保留** | 砍了 agent 无法留痕 |
| 4 | `lead_report` | `📋 lead 汇报...`（ops.rs:3524） | `get report`、用户 | **保留** | 同 #3 |
| 5 | 邮件发送失败提示 | `⚠ 邮件通知没发出去`（ops.rs:3302） | 用户 | **可砍** | 失败信息只在 stderr 已有，写 note 还会覆盖正文（覆盖式下把报告冲掉） |
| 6 | `release` 放弃 | `↩️ 任务退回队列`（ops.rs:4855） | 用户 | **可砍** | 状态已转 released + 列1，用户看列就知道；note 写这个是噪音 |
| 7 | `apply_agent_tag` 写 aN | `claim.note = tag`（ops.rs:4286） | `find_active_claim_by_tag`、`lead_finalize_peers` | **迁走** | 迁到 TaskState.tag，note 不再存 tag（Q3） |
| 8 | `ask` 写问题正文 | `❓ 需要你确认 + 状态/列说明`（ops.rs:3224） | 用户、"待回复"字段镜像 | **可简化** | 问题已镜像到"待回复"字段（ops.rs:3316），note 里可只留报告 |
| 9 | `read_task_notes` 读 memory/skill 正文 | 记忆/技能内容（ops.rs:5030/5350） | 能力系统 | **保留** | 这是 memory/skill 任务的正文，跟普通 note 用途不同 |
| 10 | `get report` 读 note | 整个 note | lead 查报告 | **保留** | 但需定义"note 只放简报+报告"后，get report 读到的就是简报/报告 |

### note 现状回答

**当前 note 不是纯简报**。它是"覆盖式写入的混合内容"：
- 建任务时 = 任务正文
- ask 时 = `📋 报告 + ❓ 问题`（覆盖正文）
- append_note = 结论文本
- 覆盖式下"后写覆盖前写"，简报写 note 的设计**还没接上**（subagent_brief 仍走 dispatch 文件）

---

## 推荐砍法清单

### 立即砍（低风险）
1. **邮件失败写 note**（ops.rs:3302）—— 删，stderr 已有日志
2. **release 写 note**（ops.rs:4855）—— 删，状态/列已表达
3. **claim.note 存 aN** —— 迁 TaskState.tag，note 字段从 Claim 结构删除（跟 state 一起砍）

### 简化（中风险）
4. **ask 写 note 的格式** —— 去掉 `❓ 需要你确认` 那一段（问题已在"待回复"字段），note 只留报告正文
5. **note 内容定义** —— 明确为"简报/报告"，建任务写简报、ask 覆盖写报告、get report 读报告

### 保留（不能砍）
6. 建任务正文（简报）、append_note、lead_report、memory/skill 正文、get report

### 依赖 Q3 决定
7. **收尾联动** —— 建议部分删：改用 parentTaskId + TaskState.tag，保留联动行为

---

## note 砍完后的数据流建议

```
建任务:  note = 简报（bridge 读这里注入 subagent，替代 dispatch 文件）
ask 报告: note = 报告正文（覆盖简报），get report 读到报告
问题:    只写"待回复"字段 + wake payload，不进 note
aN tag:  TaskState.tag，不进 note
邮件失败: 只 stderr，不进 note
release:  只状态/列，不进 note
```

（证据行号见上文各节。）
