# tba sub <target> 与裸 tba sub 是否冲突（只读调研）

- claim_id: clm-18eaad1c59b54ad4-0
- 范围: D:\dev\mcp\src（Rust），只读；未编译、未改源码、未提交。

## 结论速览

1. **不抢同一把监听单例锁。** 手动 `tba sub <claim_id> --agent-tag agent-N` 走的是 target 分支（`cmds.rs:2204-2264`），不进入 `subagent_watch`（`cmds.rs:500-503, 2231-2249`），不读写 `data/sub/<key>.lock|.pid`。单例锁只约束裸监听自己。
2. **dispatch 共用目录，但正常不覆盖。** 两边都调 `write_dispatch`（`cmds.rs:373-391`），目录都是 `data_dir()/dispatch`（`cmds.rs:380`），文件名都是 `{safe_tag}-{claim.claim_id}.json`（`cmds.rs:382-383`）。裸监听固定 tag=`agent-auto`（`cmds.rs:603`），手动用 `--agent-tag`（`cmds.rs:2253`）。同 claim 不同 tag → 两个文件；不同 claim → 不同文件。只有“同 claim + 同 tag”才会被 `std::fs::write` 截断覆盖（`cmds.rs:389-390`），该写入没有锁。
3. **同一任务被两边派：Rust 侧不合并、不去重。** 裸监听写 `agent-auto-<claim>.json` 并 `post_wake_request`（`cmds.rs:603, 636-639`）；手动写 `agent-N-<claim>.json`，只打印 `DISPATCH=` 回执，不调 wake（`cmds.rs:2260-2264`）。两份文件可并存；是否重复派取决于 DSH bridge 消费策略，不在 Rust 源码内。标题前缀不会叠加（见场景3）。
4. **多个手动并发不同任务：dispatch 文件本身不冲突，但台账有竞态。** `write_dispatch` 无锁（`cmds.rs:389`），路径按 claim_id 分开，所以不同任务不覆盖同一文件；但 `apply_agent_tag` → `store.patch_claim` / `save_claims` 无 OS 锁（`ops.rs:3696-3705`；`store.rs:217-225, 243-260`）。真正的 `claims.lock` 只在 `claim()` 领队列任务时用（`ops.rs:1509`；`store.rs:298-321`）。同 `agent-N` 还会 dedupe 合并（`ops.rs:3722-3763`），不是独立并行派单。

## 场景 1：裸监听常驻 + 手动给另一个 target 派单，是否互相干扰？

**结论：监听层面不干扰；台账层面有极小竞态窗口。**

- 裸监听启动才抢单例锁：`sub/<workspace_hash-agent>.lock` + `.pid`（`cmds.rs:513-539`）；key 由 `ops::sub_key` = 工作区哈希 + agent 生成（`ops.rs:1676-1689`）；抢锁用 `try_lock_path` OS 文件锁，带 3 次有界重试与杀旧 PID（`cmds.rs:394-428`；`store.rs:578-588`）。
- 手动带 target 的代码路径在 `cmds.rs:2204-2264`：从 `store.active_claims()` 找已领任务（`cmds.rs:2208`），打 tag（`cmds.rs:2253-2256`），写 dispatch（`cmds.rs:2261`），然后直接 return。没有 `subagent_watch`、没有 `.lock/.pid` 操作。
- 裸监听每轮 `store.beat_agent(&agent)` 续命（`cmds.rs:580`；`store.rs:276-291`），`claim()` 只跳过 running 且心跳新鲜的 claim（`ops.rs:1519-1524`），所以不会把同一条已领任务再领一次。
- 手动目标必须是已领活动 claim；未领的任务会报“找不到 claim_id … 先 tba go/take”（`cmds.rs:2226-2228`）。因此手动派单不会从裸监听的队列里抢任务。
- 注意：`beat_agent` 和手动 `patch_claim` 都是 load-modify-`save_claims`（`store.rs:243-260, 276-291`），不共享 `claims.lock`；极端时序下可能互相覆盖台账写。这是实现上的竞态，不是两条派单链的语义冲突。

## 场景 2：两边写的 dispatch 是否同一份文件/目录？会覆盖吗？

**结论：同目录、同命名规则；正常不覆盖，同 claim+同 tag 会覆盖。**

- `write_dispatch` 固定写到 `crate::config::data_dir().join("dispatch")`（`cmds.rs:380`），文件名 `{safe_tag}-{claim.claim_id}.json`（`cmds.rs:382-383`），用 `std::fs::write` 一次性截断写（`cmds.rs:389-390`），无 create_new、无追加、无锁。
- 裸监听传 `"agent-auto"`（`cmds.rs:603`），得到 `agent-auto-<claim_id>.json`；手动传 `--agent-tag agent-N`，得到 `agent-N-<claim_id>.json`（`cmds.rs:2253, 2261`）。
- 因此：同一 claim 两个不同 tag → 两份文件并存，互不覆盖；不同 claim → 文件名天然不同。只有手动也写 `--agent-tag agent-auto` 且指向同一 claim，才会与裸监听写同一路径，后写覆盖前写。
- Rust 侧没有任何 dispatch 去重/清理逻辑；`post_wake_request` 只把 `dispatchPath` 放进 wake payload（`ops.rs:44-85`，尤其 78 行），不负责文件生命周期。

## 场景 3：同一任务既被裸监听领到、又被手动派单，会重复派或标题改两次吗？

**结论：会有两份 dispatch 文件，但不会叠加 agent-tag 前缀；是否“重复派”由 bridge 决定。**

- 裸监听 `claim()` 新建 claim 时 `note` 为空、`task_name` 是原标题（`ops.rs:1574-1594`），只写 `agent-auto` dispatch 并 wake（`cmds.rs:603, 636-639`）；它不改标题。
- 手动派单找到这条活动 claim（`cmds.rs:2208-2211`），`apply_agent_tag_reuse` → `apply_agent_tag` 调 `agent_tagged_title`（`ops.rs:3696-3705`）。`agent_tagged_title` 先剥掉已有 `agent-xxx:` 再拼新 tag（`ops.rs:3678-3691`），所以标题变为 `agent-N:原标题`，不会变成 `agent-N:agent-M:原标题`。
- 重复手动同一 tag：`apply_agent_tag_reuse` 发现 `old.claim_id == claim.claim_id` 直接返回，不再改标题（`ops.rs:3739-3741`）；但 `write_dispatch` 仍重写同一个 `agent-N-<claim>.json`。
- 重复手动换 tag：`agent_tagged_title` 先剥旧前缀再写新前缀（`ops.rs:3686-3690`），最终前缀是最后一次的 tag，不叠加。
- 重复派风险：Rust 不做同 claim 去重。`agent-auto-<claim>.json` 与 `agent-N-<claim>.json` 可同时存在；裸监听发 wake、手动不发 wake（`cmds.rs:2260-2264`）。若 bridge 按目录全量消费，就可能重复派；若只按回执/最近一次 wake 消费，则不会。Rust 源码里没有这一层保证。
- 边缘情况：若裸监听的 claim 心跳超时被 `sweep` 回退到队列再领（`ops.rs:1551-1557` 会标旧 claim reverted 并新建 claim_id），会产生新 claim_id 的新 dispatch 文件与新 wake，同一 task_id 可能再次被派；这是队列重领，不是手动 tag 直接导致。

## 场景 4：多个 tba sub <target> 并发派不同任务，有锁保护吗？

**结论：dispatch 文件靠路径分隔而非锁；台账写无锁；同 tag 会被 dedupe。**

- `write_dispatch` 没有加锁（`cmds.rs:373-391`），但路径含 `claim_id`（`cmds.rs:383`），不同任务写不同文件，互不覆盖。同 claim + 同 tag 并发则最后写入胜出。
- `apply_agent_tag` 写远端标题 + `store.patch_claim` 写 note（`ops.rs:3696-3705`），`patch_claim` 是 load→modify→`save_claims`（`store.rs:243-260, 217-225`），没有调用 `lock_claims`。`beat_agent` 同理（`store.rs:276-291`）。
- `claims.lock` 只在 `claim()` 的“读台账→选任务→写台账”临界区使用（`ops.rs:1507-1518`；`store.rs:298-321`）。手动 target 路径不领任务，因此不经过这把锁。
- 同 `agent-N` 打给不同任务时，`apply_agent_tag_reuse` 找到同项目同 tag 的活动 claim 后合并：更新旧 claim 标题/note，`finish` 掉新 claim，返回旧 claim（`ops.rs:3722-3763`）。随后 `cmds.rs:2255-2261` 用返回的旧 claim 写 dispatch，所以第二个任务的回执/派单会落到第一个 claim 上，不是两份独立派单。

## 依据文件索引

- `src/cmds.rs:372-391` write_dispatch；`:394-428` acquire_sub_lock；`:500-659` subagent_watch；`:2204-2264` 手动 target 派单。
- `src/ops.rs:1438-1458` SubPoll/classify；`:1462-1524` claim 与心跳过滤/台账锁；`:1676-1689` sub_key；`:3678-3763` agent tag 标题与复用；`:44-85` post_wake_request。
- `src/store.rs:205-260` append/save/patch_claim；`:276-291` beat_agent；`:298-321` lock_claims；`:330-342` find_active_claim/active_claims；`:578-588` try_lock_path。

## 未覆盖范围

- DSH bridge 如何消费 `data/dispatch/*.json`、是否按 claim 去重，不在 Rust 源码；本报告只描述 Rust 侧产出。
