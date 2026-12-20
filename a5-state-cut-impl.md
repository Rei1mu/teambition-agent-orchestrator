# a5: 砍 state/ask_at/tag 迁移实现报告（按 lead 选定的 B 方案）

task_id: state-cut-impl
范围确认：原 dispatch 文件 C:\Users\user\tba\data\dispatch\a5-state-cut-impl.json 运行时不存在；
lead 明确选 B —— 本轮只做 ask_at/tag 迁 TaskState + 删 claim.note 存 tag + 收尾联动改
parentTaskId/TaskState.tag；Claim.state 暂留，等 a6 完成后串行单独处理。已按此执行。

## 1. TaskState 扩展（src/store.rs）

- TaskState 新增 ask_at: String / tag: String，都带 #[serde(default)]，
  与既有 session/uid/uidvalidity 共用 data/task-state.json，按 task_id 键。
- 新增 Store API：ask_at(task_id) / set_ask_at / clear_ask_at /
  agent_tag(task_id) / set_agent_tag / task_ids_by_tag(tag)。
  写全部走既有 update_task_state → .task-state.json.tmp + rename（10 次重试），即原子写。
- Claim 删除 ask_at 字段；全仓 Claim 构造字面量同步删除（ops.rs / cmds.rs / aggregator.rs）。
- 新增单测 ask_at_and_agent_tag_roundtrip_by_task_id：验证按 task_id 读写、
  同 tag 反查、清 ask_at 不冲掉同条目 tag/邮件水位；旧文件缺字段仍走 Default（断言补了 ask_at/tag）。

## 2. ask_at 读写全量改道（src/ops.rs、src/aggregator.rs、src/cmds.rs）

- ops.rs ask_with_report：写 store.set_ask_at(&claim.task_id, &asked_at)，不再塞进 patch_claim。
- ops.rs resume：读 store.ask_at 过滤「提问之后」评论；store.clear_ask_at 清水位。
- ops.rs inbox：先按 claim_id 取 ask_at 建 map，再按时间排序。
- ops.rs wait：自动补 ask 守卫、每轮回读基准、回复后清水位，全部走 store。
- ops.rs orphan_waits / orphan_block_msg：无心跳时用 TaskState.ask_at 兜底；后者补 store 参数。
- aggregator.rs 评论轮询 / dispatch_reply：store.ask_at(&c.task_id) 判 has_ask。
- cmds.rs inbox 展示：store.ask_at(&c.task_id) 算等待时长/断线标记。
测试夹具 fake_waiting 不再写 Claim.ask_at；孤儿相关测试显式 store.set_ask_at。

## 3. tag 从 claim.note 迁走（src/ops.rs）

- apply_agent_tag：改为 store.set_agent_tag(&claim.task_id, tag)，
  远端标题 aN: 前缀逻辑不变；不再写 claim.note。
- find_active_claim_by_tag：改为 store.task_ids_by_tag(tag) 求交集，
  仍限定同 project、非 lead、活动 claim。
- apply_agent_tag_reuse：命中同 tag 旧 claim 时只更新旧标题、收掉新 claim；
  删掉原来的 note 合并（note 已不承载 tag/需求文本）。
- mail_source_tag / mail_from_name / mail_subject / mail_body / notify_by_mail
  全链路加 store: &Store 参数，tag 从 TaskState 读；返回类型相应改 String/Option<String>。
  相关单测改为 store.set_agent_tag 造夹具。

## 4. 收尾联动改 parentTaskId / TaskState.tag（src/ops.rs）

lead_finalize_peers：
- 收尾者 tag 从 store.agent_tag(&closing.task_id) 取，不再读 closing.note。
- lead 回 1：用 read_task_notes_with_parents 批量取远端 parentTaskId，
  只收 parentTaskId == closing.task_id 的子任务；离线/字段缺失时退回原「同 agent」口径，避免漏收。
- 子代理回 1：按 store.agent_tag(&c.task_id) 同 tag 收尾。
- 活动/已解决过滤与 close_claimless_done_tasks 保持不变。

## 5. 验证

- 命令（MSVC 环境）：cargo +stable-x86_64-pc-windows-msvc test --offline
- 结果：test result: ok. 252 passed; 0 failed; 0 ignored（tba bin），tbagui bin 0 tests ok。
- 全仓 grep：Claim.ask_at / 从 note 读 agent tag 的读取点均为 0；
  set_ask_at / set_agent_tag 写入点 23 处，均落在 store/ops/aggregator/cmds。

## 6. 需要 lead 知道的一件事

我最后一次跑全量测试时 252 passed。之后 a7（删除离线模式）正在改 src/config.rs / src/ui.rs，
工作区暂时出现 18 条 no field offline on ... 编译错误（E0609），全部来自 a7 的在途改动，
与本次 a5 改动无关；我未触碰 config.rs / ui.rs / offline。等 a7 收尾后需由集成方重跑一次全量测试。

## 7. 未做（按 B 方案刻意保留）

- Claim.state 字段及其全部读写、is_active / is_running 未动。
- claim.note / last_note 的简报、报告、失败提示等用途归 a6，未碰。
