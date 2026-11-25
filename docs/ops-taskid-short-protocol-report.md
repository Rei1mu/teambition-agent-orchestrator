# ops.rs task_id / 子任务 / 短协议改造报告（impl-core2）

claim: clm-18ea883071f10a2c-0；项目 6ae06170a7e3251f8323ead4
改动文件：仅 src/ops.rs（create.rs 的 2 处注释是其他 agent 的既有改动，未碰）
未跑 cargo（按 lead 指令统一编译）；以下为静态检查结果。

## 一、改动函数清单（src/ops.rs）

- `wake_session_id`：改为先读 Store.task_state(task_id).session → 兼容旧 waits/<id>.session → DSH_SESSION_ID
- `wake_role`（新增）：从任务标题前缀 lead:/aN（agent-N 兼容读取）推 role，取不到留空
- `wake_payload`（新增，单测可直调）：payload 改为 {sessionId,text,raw,ts,action,kind,taskId,role,dispatchPath?}，删除 claimId
- `post_wake_request` / `write_wake_request`：参数语义变为 task_id，调用 wake_payload
- `claim`：删除 heartbeat 新鲜度过滤（保留列1 接管逻辑）；Claim.claim_id = picked.id（=task_id）；heartbeat_at 写空
- `take` / `start_with_parent`：Claim.claim_id = task_id；heartbeat_at 写空
- `start`：委托 start_with_parent(..., "")
- `start_with_parent`（新增）：parentTaskId 建任务；服务端拒绝时 eprintln 告警并回退独立任务
- `Ctx::create_task`：委托 create_task_with_parent(..., "")
- `Ctx::create_task_with_parent`（新增）：direct/fallback 两套 task.create 参数都带 parentTaskId（非空时）
- `task_new`：先 bind_lead_task_id 拿 lead task_id → subtask_title → start_with_parent；tag 口径改 aN
- `subtask_title`（新增）：标题前缀用 tag；已带 aN:/lead: 不重复加
- `ask`：session 改存 store.update_task_state(task_id).session（不再写 waits/*.session）；删除 heartbeat_at 写入
- `resume`：删除 heartbeat_at 写入
- `beat`：no-op（保留签名，只回读 claim）
- `sweep`：no-op（保留签名，返回空 vec）；reap_external_done 未动
- `clear_stale_task_state`（新增）：新 lead 时 store.clear_task_states() 整表清空
- `bind_lead_task_id`：新建 lead 分支调用 clear_stale_task_state；session→lead task_id 写入不变
- `mail_body` / `mail_subject` / `wait`：marker 全部用 claim.task_id，注释同步
- `workflow_text_zh`：删 beat 句与心跳超时句；派活改 `tba sub <task_id> --tag aN` + DISPATCH 一行；交回改 `tba lead report --text`
- `subagent_brief`：footer 改短协议（name=aN / description 3-5 字 / prompt 只贴 DISPATCH / 简报 bridge 注入）
- `subagent_workflow_text`：详情写文件 + 最后一条只发 OK aN <path> / FAIL aN <path>；保留 git/记忆/大文件/ask 红线
- `ENTRY_BODY`：加入 lead/subagent 短协议段（全程只用 aN 与 task_id）
- 单测：workflow_keeps_key_invariants / draft_branch_uses_task_new / subagent_brief_uses_task_id_receipt / subagent_brief_footer_states_agent_number_rule 同步；新增 6 个离线测试（wake payload、task-state 优先、marker 用 task_id、sweep no-op、tag 前缀、清表）

## 二、静态验证结果

```
git diff --check -- src/ops.rs src/create.rs  → exit 0
src/ops.rs 中 new_id( 调用：0
src/ops.rs 中 pub fn sweep：1（no-op）；pub fn beat：1（no-op）
顶层 pub fn 重名检查：无
wake payload 字段：taskId + role；claimId 仅出现在「断言不存在」的测试里
mail marker：mail_subject/mail_body/wait 全部使用 claim.task_id
新离线测试 6 个已写入 ops.rs 的 #[cfg(test)] mod tests
```

未执行 cargo build/test（按 lead “我统一编译”指令）。请 lead 编译后确认全部单测通过。

## 三、风险与需 lead 处理

1. ENTRY_BODY 改了入口块正文，但 `ENTRY_VERSION = env!("CARGO_PKG_VERSION")`；**必须 bump Cargo.toml 版本**并重建部署，已有 AGENTS.md 才会被重写。Cargo.toml 不在我的文件范围。
2. 邮件 marker 的**解析**在 aggregator.rs（extract_claim_marker）与 mail.rs（marker_hit/clean_reply），不在我文件范围；生成侧已改成 [TB task_id]，旧 clm- 兼容读取需由 impl-cli2 / impl-state2 确认。
3. 去掉 claim() 的 heartbeat 过滤后，列1 的任务一律可选；已有活动 claim 由 reverted 逻辑接管。若服务端不支持移列、领走的任务仍留列1，理论上同一 agent 再次 claim 可能重领——这是删除心跳依赖的必然代价，需产品确认。
4. bind_lead_task_id 在“同会话多项目”场景，第二个项目新建 lead 时也会清表，可能清掉第一个项目的水位/session；当前设计是“换 lead session 整表清空”，若需按项目隔离需再拍板。
5. 子任务标题前缀语义按“标题已带 aN:/lead: 则不重复加”实现（brief 里“用 tag（aN/lead 不加）”的解读）；若理解不同请指出。
6. short protocol 的 OK/FAIL 由生成文案规定，CLI/bridge 侧格式已由 impl-cli2 确认一致。
