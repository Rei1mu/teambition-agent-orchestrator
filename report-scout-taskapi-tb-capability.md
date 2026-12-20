# Teambition MCP 工具能力只读调研（scout-taskapi）

- claim_id: clm-18eaaf2c5d9dfa44-0
- 任务: 梳理 create/status/list/column move 工具、批量能力、子任务识别、记忆列改造点、tba task new/list/complete 设计
- 范围: 只读。grep/read 源码与文档；解析 `target/release/data/tools-cache.json`（真实 tools/list 缓存，163 个工具）核对参数。未改源码、未编译、未提交。

---

## (a) create / status / list / column move 的实际工具名与参数

### 角色映射（docs/Teambition-能力清单.md:290-305）
| 角色 | 真实工具 |
|---|---|
| create_task | `teambition.task.create` |
| update_task | `teambition.task.update` |
| move_task（改工作流状态） | `teambition.task.update-status`（mock 兼容 `task.move`，但真实语义是「移到别的项目」，不能当改状态用；见 src/ops.rs:1034-1037） |
| list_tasks | `teambition.project.task-query` |
| get_task | `teambition.task.query` |
| move_to_list（移看板列） | `teambition.task.update-stage` / `teambition.task.update-list`（src/tools.rs:368-370 后缀识别） |

> 注意 docs/Teambition-能力清单.md:10-24 仍写「看板列只读、不能建列」，已过期。tools-cache.json 里确有 `project.task-list-create` / `task-list-update-name` / `task-list-order-update`，src/ops.rs:1125-1130 注释也已作废旧结论。

### 代码里实际传的参数
- **建任务** `Ctx::create_task` src/ops.rs:862-922：`{"projectId", "taskflowstatusId"|"tfsName", "content":标题, "note":正文, "sfcId"?}`。不能传 `stageId`（schema `additionalProperties:false`，见 src/ops.rs:871-876）。真实只允许建在 `kind=start` 状态，所以失败退化为「先建在默认 start → 再 move_task」。
- `create_marked_task` src/ops.rs:694-709：先建在「未完成」再挪目标态。
- **列任务** `Ctx::list_tasks` src/ops.rs:711-773：TQL 依次试 `taskflowstatusId = '<id>' AND isArchived = false` → `tfsId = ...` → 粗筛 `stageId = ...` → 全量；带 `enrichFields:"tag"`，按 created 排序。`stageId` 是看板列 id，不是阶段 id（src/ops.rs:717-721）。
- `list_tasks_in_list` src/ops.rs:783-810：只能全量拉 `isArchived = false` 再本地按 `list_id` 过滤（TQL 按 stageId 过滤实测返回 0 条却报成功）。
- 分页 `list_tasks_page` src/ops.rs:812-841：请求参数 `pageToken`，响应字段 `nextPageToken`，最多 50 页。
- **改标题/备注** `update_task_content` src/ops.rs:935-959：必须分两次调用，`{"taskId","content"}` 改标题、`{"taskId","note"}` 改备注，混传曾把标题写进备注。
- **改状态** `Ctx::move_task` src/ops.rs:1034-1066：候选工具 `task.update-status` / `task.move` / `task.update`；参数三选一 `{"taskId","taskflowstatusId"}` / `{"taskId","tfsName"}` / 带 id 的合并形态。`move_task_if_changed` src/ops.rs:1022-1032 必须挡 no-op（服务端把任务设成现态会 contract_violation）。
- **移看板列** `Ctx::move_to_list` src/ops.rs:1245-1279：先查列清单（`task_lists` src/ops.rs:1084-1104），再试 `{"taskId","stageName","projectId"}`、`{"taskId","stageId","projectId"}`，已在目标列直接算成功。

### tools-cache.json 里的 schema 要点（原始字段）
- `task.create`: required=[`content`,`projectId`]；可选 `taskflowstatusId`/`tfsName`、`note`、`taskListId`(API stageId)、`taskGroupId`、`sfcId`、`parentTaskId`、members/日期/优先级。
- `task.update-status`: required=[`taskId`]（24 位 hex）；`taskflowstatusId` 或 `tfsName` 二选一；`tfsUpdateNote` 可选。
- `task.update`: required=[`taskId`]；可改 content/note/executorId/dueDate/startDate/priority/sprintId/customfieldValue。
- `project.task-query`: required=[`projectId`]；参数 `unfinished`(boolean)、`tql`、`assignedToMe`、`pageSize`(默认10)、`pageToken`、`enrichFields`、`includeArchived`。
- `task.update-list`: required=[`taskId`]；`taskListId` 或 `default`。`task.update-stage`: required=[`taskId`]；`stageId` 或 `stageName` + `projectId`/`tasklistId`。
- 建列: `project.task-list-create` required=[`projectId`,`taskGroupId`,`name`]（`prevTaskListId` 可省=追加末尾）；改名 `task-list-update-name` required=[`projectId`,`taskListId`,`name`]；排序 `task-list-order-update` required=[`projectId`,`taskGroupId`,`taskListIds`]。分组来自 `project.task-group-query`（src/ops.rs:1106-1123）。

---

## (b) 有没有批量更新/批量移列，能加速到什么程度

**结论：没有跨任务的批量写工具。** 163 个工具里：
- `task.update` 描述写「批量更新标题、备注、负责人……」，但 schema 只有单个 `taskId`（required），是「一个任务批量改多个字段」，不是「一批任务改同一字段」。没有 `taskIds` 数组。
- `task.update-status` / `task.update-list` / `task.update-stage` 都是 required=[`taskId`]，一次只能动一条。
- `task.customfield-table-update` / `project.file-batch-detail` / `project.task-list-order-update` 的批量数组分别是表格单元格、文件详情、**列的顺序**，都不能批量移任务。

现有代码也是一条一条挪：`close_tasks_in_lists` src/ops.rs:1878-1917 对每个 task 调 `move_task_if_changed`，再 `move_to_list`。而 `move_to_list` 每次都重新 `task_lists()` + `task_list_id()`（src/ops.rs:1257,1287-1305），所以一条任务约 4 次接口调用（列清单 + 当前列 + 改状态 + 改列）。

**可加速到什么程度（不引入新工具的前提下）：**
1. 一次 `task_lists()` 缓存列 id；列任务时 `TaskInfo.list_id` 已有当前列 id（src/tools.rs:564），直接 `tb.call("teambition.task.update-list", {"taskId","taskListId"})`，把每任务 4 次降到 1 次写调用（外加一次全量列表查询）。
2. 这 1 次写调用彼此独立，可有限并发（建议 5~10）→ N 条从「4N 次串行 RTT」降到「约 N/P 批 RTT」。**上限就是受并发度限制的 N 次单任务写**，不存在 O(1) 批量接口。
3. 必须保留 no-op 跳过（src/ops.rs:1022-1032）和失败收集；并发写要限流，服务端对同态重复写会 contract_violation。
4. 读侧已有批量范式可复用：`read_task_notes` src/ops.rs:4479-4511 用 `task.query` + 逗号拼接 `taskId`，每 30 个一批取 note。若 list 接口不带 parentTaskId，可用同样方式补查详情。

---

## (c) 子任务识别 + 列出所有「未完成」task（只取 id/content）

### 子任务字段是 `parentTaskId`，不是 `parentId`
- `task.create` 的 `parentTaskId`（父任务 ID）、`task.query` 的 `parentTaskId`（查某父任务的子任务列表）、`task.update-parent` 的 `taskId`+`targetId`；见 tools-cache.json 与 report-agent-1-tb-subtask.md:6-14,31-41,59-69，docs/Teambition-能力清单.md:118-130。
- **当前 tba 没解析它**：`TaskInfo` src/tools.rs:556-574 无 parent 字段；`parse_task` src/tools.rs:592-644 不读 `parentTaskId`。要排除子任务，需：
  - 在 `TaskInfo` 加 `parent_task_id: String`，`parse_task` 从 `parentTaskId` / `parentId` / `parent` 取值；
  - 或保守做法：对每个候选调 `task.query parentTaskId=<父id>` 建子任务 id 集——O(N) 次调用，慢，不推荐；
  - 折中：先用 `project.task-query` 的返回试解析；若服务端不带该字段，再按 `read_task_notes` src/ops.rs:4479-4511 的 30 个一批方式调 `task.query`，带 `fields:["taskId","content","parentTaskId"]`（`parentTaskId` 是否在 fields 白名单尚未验证；已知 `stageId` 不支持，见 src/ops.rs:1283-1285）。落地前用 `tba raw teambition.project.task-query --args '{"projectId":"...","unfinished":true}'` 看一眼真实返回。

### 列所有「未完成」状态 task
- 工具层已有专用开关：`teambition.project.task-query` 的 `unfinished: boolean`（tools-cache.json），无需自己写 `isDone = false` TQL。当前 src 里没人用过 `unfinished`（grep 0 处）。
- 实现落点：在 `Ctx::list_tasks` 旁（src/ops.rs:711-841）新增 `list_unfinished_tasks(project_id)`，base=`{"projectId":..., "unfinished":true, "enrichFields":"tag"}`，复用 `list_tasks_page` 分页 + `parse_task`。备选 TQL `isDone = false AND isArchived = false`，字段名需实调验证。
- 过滤规则（新增函数内）：
  - 排除子任务：`parent_task_id` 非空；
  - 排除 `mem` / `skill` 用途状态（常量 src/config.rs:45-46；现成范例 `bulk_close_task_ids` src/ops.rs:1848-1874 用 `stages` 把状态名映射后跳过）；
  - 语义确认：`未完成/进行中/待回复` 的 kind=unset，`已解决/已完成` 的 kind=end（src/ops.rs:116-117,579；docs/REFERENCE.md:425）。`unfinished=true` 大概率等价于 isDone=false，即**不含**「已解决/已完成」。若用户想要的「未完成」包含「已解决」，要改成显式状态集合过滤——这点建议 ask 用户确认。
  - 「未完成任务若不在未完成列自动移回」：用 `task_lists`（src/ops.rs:1084-1104）取 `cfg.tasklist_queue` 的列 id，与 `TaskInfo.list_id` 比，不同则 `move_to_list`（src/ops.rs:1245-1279）；已在 `claim` src/ops.rs:1477-1490 有同类「按列查而不是按状态查」的处理可参照。

### 输出 id/content 的坑
Teambition 的 `content` 是**标题**（docs/REFERENCE.md:1087；src/tools.rs:594-602）。当前 `TaskInfo.title` 才是 Teambition content，`TaskInfo.content` 存的是 note 正文。给用户/sink 展示「id/content」应打印 `task_id + title`（必要时另附 note），别把 note 当 content。

---

## (d) 新增第 6 列「记忆」要改的常量/函数/文案

1. **src/config.rs:75-111**
   - 加 `pub const DEFAULT_TASKLIST_MEMORY: &str = "记忆"`（不要挂在 STAGE_* 里，它不是工作流阶段）；
   - `TASKLIST_WANT: [&str; 5]` → `[&str; 6]`，追加 DEFAULT_TASKLIST_MEMORY（顺序建议放最后，建列时追加到末尾）；
   - `TASKLIST_LEGACY` 不用加数字映射（没有「6=记忆」的老列）；`tasklists_ready` src/config.rs:107-111 自动跟着 TASKLIST_WANT 变成 6 列校验；
   - 测试 src/config.rs:475-495 全要改成 6 列（含「缺记忆列 → false」一条）。
2. **src/config.rs:198-209,325-338,365-378,432-446**
   - Config 加 `#[serde(default = "default_tasklist_memory")] pub tasklist_memory: String`；
   - `Default::default()` 加字段；`Config::load` 的 `upgrade_tasklist_name` 调用列表加一行（即使无 legacy 也保持结构一致）；新加 `default_tasklist_memory()` 放在 432-446 附近。
3. **src/ops.rs:1125-1236 `ensure_tasklists`**：缺列检测 1186-1193 与建列循环 1212-1228 都遍历 TASKLIST_WANT，常量扩成 6 后自动会建「记忆」列（依赖 `project.task-list-create` + `default_task_group` src/ops.rs:1106-1123）。老服务端没工具时走 errors 兜底。
4. **src/ops.rs:3362-3437 `tasklist_guidance`**：
   - 3395「✓ 5 个看板列已齐全（未完成/进行中/待回复/已解决/已完成）」→ 6 个并加「记忆」；
   - 3424-3435 兜底文案「手动补这 5 个看板列」+ 5 行列名 → 6 行，记忆写「记忆（mem/skill 任务放这里）」；
   - 相关单测 src/ops.rs:6422-6469（5 列齐全/缺列断言）同步更新。
5. **src/ops.rs:5647-5659 生成给 agent 的文案**：「5 个看板列直接用中文状态名：…」和「兜底：手动补这 5 个看板列」要改 6 个。
6. **本地配置归一化** src/cmds.rs:1767-1776（Cmd::Init）加 `cfg.tasklist_memory = DEFAULT_TASKLIST_MEMORY.to_string()`；否则老 config.toml 落盘会缺字段（serde default 能读，但 init 重写时已有字段列表不含它）。
7. **把 mem/skill 任务放进记忆列**：现在只设工作流状态，不设列。落点：
   - `append_memory` src/ops.rs:4652-4680（建完 `create_marked_task` 后）→ `ctx.move_to_list(&id, project_id, &cfg.tasklist_memory)`；
   - `push_skill` src/ops.rs:4929-4946（`create_marked_task` 后，以及 4940 更新已有 skill 时）同样补移列；
   - `ensure_memory_state` / `Cmd::Memory --init`（src/cmds.rs:2945-2958）顺带确保第 6 列存在（调 `ensure_tasklists` 即可）。
8. 注释/文档顺手改：src/tools.rs:539、src/cmds.rs:1169/1799、src/create.rs:121 的「5 个中文列」；docs/REFERENCE.md:455 里 `tasklist_queue/claim/wait/done/closed` 列表加 memory；docs/Teambition-能力清单.md:10-24 的「列只读」过期结论建议一并纠正。

---

## (e) `tba task new/list/complete` 参数与实现落点（设计，不实现）

### CLI 定义（src/main.rs:39 `enum Cmd`）
建议在 `Start`（src/main.rs:271-288）附近加 `Task { action: String, ... }` 或三个独立变体；派发在 `cmds::run()` 的 match（src/cmds.rs:1544 起），紧邻 `Cmd::Claim`（2288）/ `Cmd::Done`（2782）。

### 1. `tba task new --tag aN`
- 参数：`--tag <String>` 必填；`--project <id>` 可选（走 `resolve_project`）；`--title <String>` / `--note <String>` / `--file <md>`（沿用 Start 的取值优先级，src/cmds.rs:2344-2369）；可选 `--agent`。
- **待确认**：现有打标只认 `agent-` 前缀（`apply_agent_tag` src/ops.rs:3719-3728、`find_active_claim_by_tag` 3733-3743 明确 `tag.starts_with("agent-")`）。用户写的是 `aN`：若字面就是 `a1/a2`，要么放宽校验，要么在 CLI 里把 `aN` 映射成 `agent-N`。建议 ask 用户。
- 实现：复用 `ops::start(store, project, title, note, agent)`（src/ops.rs:2298-2387，建任务→未完成→进行中→列进行中→建 claim），随后 `ops::apply_agent_tag_reuse`（3748-3786）写 `claim.note` 首行 tag + Teambition 标题前缀 `aN:`，重复 tag 合并到同一活动 claim。输出 `task_id` 与 `claim_id`（claim_id 完全取消是用户另外的改造项，届时这里只输出 task_id）。
- old `tba start` 是否保留为隐藏别名按用户第 5 项决定；文案在 docs/REFERENCE.md:429,587,875 和 ops.rs 生成文案里都有引用。

### 2. `tba task list`
- 参数：`--project <id>` 可选；`--json` 可选；可选 `--include-done`（默认只列未完成）。
- 实现：新增 `ops::list_unfinished_tasks`（落点 src/ops.rs 711-841 附近），按 (c) 的 `unfinished=true` + 分页 + 过滤子任务、`mem`/`skill`；返回 `Vec<TaskInfo>`（必要时扩展 parent_task_id）。CLI 打印每行 `task_id<TAB>title`；`--json` 输出 id/title/note/stage/list 便于脚本消费。
- 不要依赖本地 claim 台账（sink 要的是远端所有未完成任务）。

### 3. `tba task complete <task_id|url>`
- 参数：位置参数 task_id 或任务链接（`parse_task_ref` src/ops.rs:2130-2146）；`--project <id>` 可选（缺省从 .tba/project，或 `ctx.task_project_id` src/ops.rs:1412-1426 反查）；`--stage` 可选，默认 `已完成`（需要用户确认是「已完成」还是「已解决」，见下）。
- 实现落点：**不能复用** `finish()`（src/ops.rs:1796-1809 硬依赖本地 claim_id，找不到就报「找不到 claim」）。参照 `close_done_task_by_claim_marker` src/ops.rs:1731-1770 的「只改远端」写法新增 `ops::complete_task_by_id`：
  1. `Ctx::new` → `ensure_stages(project)` → `find_stage(STAGE_CLOSED)`；
  2. `ctx.task_info(task_id)` 拿当前 stage_id / list_id；`move_task_if_changed`（1022-1032）；
  3. `ctx.move_to_list(task_id, project, cfg.tasklist_closed)`（1245-1279）；
  4. 无本地 claim 就不写台账；有 claim 时可选择顺手 `finish()`，但新命令默认按 task_id 走远端路径。
- 语义待确认：用户原话「完成用 `tba task complete <id>`」在「回 1 整批转已完成」语境下，默认应是 `已完成`；若要 `已解决` 需 `--stage 已解决`。建议 ask 用户拍板。

### 相关配套
- 交回去报告文件/note、用 task_id 查 report：现有 `tba ask ... --done --text`（src/main.rs:307-309）把正文写进 note，读取侧走 `read_task_notes`（src/ops.rs:4479-4511，按 task_id 批量查）。新 `task complete` 输出 task_id 正好可直接喂给读取侧；`claim_id` 取消时把 `Ask.claim_id`（src/main.rs:291-309）、`Note`（371-379）、`Events --claim`（357-367）等参数改成 task_id 即可，底层都有 task_id 通路。
- 测试落点：src/config.rs:475-495、src/ops.rs:6422-6479、src/ops.rs:6962-7000（批量收尾过滤）已覆盖 5 列/批量逻辑，改造后同步扩到 6 列与子任务过滤。

---

## 需要 lead 向用户确认的两点
1. `--tag aN` 的字面格式：是 `a1` 还是沿用现有 `agent-1`（现有代码只认 `agent-` 前缀）。
2. `tba task complete` 默认终态：`已完成` 还是 `已解决`；以及 `unfinished=true` 的「未完成」是否应包含「已解决」（现有 kind 口径里 `已解决` 算 end/isDone）。
