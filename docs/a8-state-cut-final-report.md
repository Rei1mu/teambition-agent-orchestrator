# a8: 砍 Claim.state（全量，远端阶段派生）

task_id: state-cut-final
项目: tba（D:\dev\mcp）
前提: a5 已迁 ask_at/tag 到 TaskState；a6 已重构 note；a7 已删全局离线模式。本轮无在途改动，串行全量砍 state。

## 设计口径

Claim 生命周期不再有本地 state 字段，统一由 **Teambition 阶段名 stage_to** 表达：
- STAGE_DOING（进行中）= 原 running/claimed，占任务、参与心跳判定
- STAGE_WAIT（待回复）= 原 waiting，占任务、不超时回收
- STAGE_DONE（已解决）= 原 done
- STAGE_CLOSED（已完成）= 原 closed
- STAGE_TODO（未完成）= 原 reverted/released/failed，已退回队列

所有阶段迁移都复用已有远端 move_task_if_changed + 本地 stage_to 同步，不再写第二套本地状态。

## 改动明细

### src/store.rs
- 删 Claim.state 字段及其 30 行语义注释；旧 JSON 里的 state 由 serde 自动忽略。
- 删 Claim::is_active() / Claim::is_running()，新增 Claim::active() / running() / ended()，全部从 stage_to 派生。
- Store::update_claim(id, state, note) 改名并改语义为 Store::set_claim_stage(id, stage, note)，只改 stage_to（note 非空仍覆盖备注）。
- Store::beat_agent 改调 c.running()；find_active_claim / active_claims 改调 c.active()；reply_eligible_claims 改为 active() || stage_to == STAGE_DONE。
- load_claims 增加**只读**旧台账兼容：历史 JSON 的 state 值映射成 stage_to（done→已解决、closed→已完成、reverted/released/failed→未完成、waiting→待回复、running/claimed→进行中），不回写文件，避免老 reverted/released 记录因 stage_to 停在「进行中」被误判为活动。

### src/ops.rs
- 三处 Claim 构造删 state 字段；set_claim_stage 全量替换 update_claim（reverted/failed/closed/released/外部收尾等）。
- close_claim / upgrade_done_to_closed / finish / ask / resume / lead_mirror / lead_finalize_peers / inbox / wait / release / orphan_waits 全部改为 stage_to 判断，错误文案也改说「阶段」。
- finish 不再计算 new_state，直接同步 to_stage；upgrade_done_to_closed 同步 STAGE_CLOSED。
- WaitOutcome::Gone 的 sidecar 字段 state 改名 stage，承载阶段名。
- 测试夹具 peer_claim 删 state 字段，参数改名 stage，内部把旧字面量 running/waiting/done/closed 映射到 STAGE_*；所有断言改读 stage_to 并用 STAGE_* 常量。

### src/cmds.rs
- show/status/wait 输出改读 stage_to；status 的 label 映射改成阶段名口径；活动/历史分组改调 active()。
- 两处测试 Claim 构造删 state；lead 断言改 active()/stage_to。

### src/aggregator.rs
- handle_message / dispatch_reply 的 done 判断改 stage_to == STAGE_DONE；补 STAGE_DONE import。
- claim() 测试夹具改 stage 参数；回 1 断言改 STAGE_CLOSED。

### src/mcp_server.rs
- ask_user 的 done 判断改 stage_to；find_active_claim_by_tag 改调 c.running()。

## 保留 / 未碰
- Claim 结构本身保留（claim_id/task_id/task_name/project_id/stage_from/stage_to/agent/cwd/时间戳/note/last_note/heartbeat_at/tasklist_from/question）。
- a5 的 TaskState.ask_at / TaskState.tag 未回退；a6 的 note 语义未动；a7 的离线删除未加回任何兼容分支。
- sweep / 心跳超时回收仍是 a6 后的空实现，仅把内部 state 判断换成阶段判断。

## 验证
- MSVC：cargo +stable-x86_64-pc-windows-msvc test --offline
  结果：tba bin 252 passed; 0 failed; 0 ignored；tbagui bin 0 tests ok。exit 0。
- grep src/：pub state: String = 0；is_active = 0；is_running = 0；update_claim( = 0；旧 state 字面量字段 = 0；WaitOutcome 的 state: String = 0。
- 仅剩两条 dead_code warning（store::beat_claim / session_age）与 ui::auto_clear_on_sub，均为本次改动前已有，与 state 砍除无关。

## 备注
- 本地缓存命令（projects/skills/caps/shot/ui）照常工作，不受本次改动影响。
- 旧 claims.jsonl 的 state 字段只做读时映射，不重写文件；下次任何 patch_claim 保存时会自然丢掉该字段。
