# Teambition MCP 能否给 task 加子任务 task（只读调研）

- claim_id: clm-18eaad56b88406c4-0
- 范围: 联网查官方 MCP/OpenAPI 文档 + 本机 `tba tools` / `tba raw` 工具目录；未改源码、未编译、未提交。

## 结论：**能，完整支持**

现在可以给 task 加子任务 task，有三条官方路径：

1. 新建即子任务：`teambition.task.create` 传 `parentTaskId=<父任务ID>`（`projectId`、`content` 必填）。
2. 已有任务改为子任务：`teambition.task.update-parent` 传 `taskId=<子任务ID>`、`targetId=<父任务ID>`。
3. 批量派发子任务：`teambition.task.dispatch` 传 `dispatchType="subtask"`。

查询侧：`teambition.task.query` 支持 `parentTaskId` 直接查某父任务的子任务列表。

## 来源链接与关键原文摘录

1. Teambition MCP 总览： https://open.teambition.com/docs/documents/68ad4901f7d70fb6fb33f159
   - 原文："Teambition MCP 服务地址：`https://open.teambition.com/api/mcp/v2`"
   - 原文："实际可用的操作以连接后发现的工具和当前账号权限为准。"
   - 该页只给场景（整理待办/推进项目/同步进展/汇总工作），未列子任务字段；因此以工具目录和 OpenAPI 为准。

2. OpenAPI 创建任务： https://open.teambition.com/docs/apis/6321c6d1912d20d3b5a4a514
   - 接口：POST `https://open.teambition.com/api/v3/task/create`
   - 原文："parentTaskId / string / 父任务id"

3. OpenAPI 改变任务的父任务： https://open.teambition.com/docs/apis/63a0818a912d20d3b56b9dea
   - 原文："## 改变任务的父任务"；"URL https://open.teambition.com/api/v3/task/{taskId}/parent"；"Method PUT"
   - 请求体："targetId / string / 目标任务ID"

4. 本机连接的 MCP 工具文档（用 `tba raw teambition.docs.get --args '{...}'` 读取，docs catalog 1.10.2）：
   - `teambition://docs/tools/teambition.task.create`
     原文：title="在指定项目创建任务或子任务；可指定分组、列表、任务类型、初始状态和自定义字段"；
     `parentTaskId` 描述="父任务 ID"；required=["content","projectId"]；requiredScopes=["task:write"]。
   - `teambition://docs/tools/teambition.task.update-parent`
     原文："将任务设为同项目目标任务的子任务；当前不能脱离父任务"；
     `targetId` 描述="目标父任务 ID（不传则变为独立任务）"；required=["taskId"]。
   - `teambition://docs/tools/teambition.task.query`
     原文：`parentTaskId`="父任务 ID，查询其子任务列表（与 --task-id 二选一）"。
   - `teambition://docs/task/dispatch`
     原文："派发类型 task 创建独立任务，subtask 创建源任务的子任务，linkedTask 创建与源任务关联的独立任务。"
   - 参考 SDK 索引： https://github.com/teambition/openapi-sdk-golang （列出 UpdateTaskParentV3 / GetV3ProjectplanTaskPlansTasksSubtasks 等）。

## 本地 tba 项目的 MCP 现状

- `tba tools` 输出："MCP 工具 (163 个)"，其中与子任务直接相关的有：
  - `teambition.task.create`：在指定项目创建任务或子任务；inputSchema 含 `parentTaskId`（父任务 ID）。
  - `teambition.task.query`：按任务 ID、父任务 ID 或 TQL 查询；`parentTaskId` 查子任务列表。
  - `teambition.task.update-parent`：将任务设为同项目目标任务的子任务；`targetId` 目标父任务 ID。
  - `teambition.task.dispatch`：`dispatchType` enum=["task","subtask","linkedTask"]。
  - `teambition.docs.get` / `teambition.docs.search`：按路径读取 Tool 文档（如 tools/teambition.task.create、task/dispatch）。
- `tba tools --json` 给出上述工具的完整 inputSchema；`tba raw <工具名> --args '<JSON>'` 可直接调用验证/取文档（本次只做读取，未执行写操作）。
- 需要区分另一层：tba 自带的 MCP server 在 `src/mcp_server.rs`：
  - `src/mcp_server.rs:7-9` `tool_defs()` 返回空数组；`:390` `tools/list` 因此通告 0 个工具。
  - `src/mcp_server.rs:32-313` `dispatch()` 的匹配项（list_projects / claim_task / start_task / ask_user / complete_task / read_memory 等）没有任何 subtask 工具或 parentTaskId 字段。
  - 这是 tba 给 agent 挂的本地 MCP server，不是它连接的官方 Teambition MCP；官方 163 个工具通过 `tba tools` / `tba raw` 暴露。若只看这个 server 会误判为不支持。
- 缺什么：**子任务能力不缺**。创建、改父、查子、批量派发都已暴露；只需按工具 schema 传 `parentTaskId` / `targetId` / `dispatchType=subtask`。

## 若支持，怎么用（示例）

1. 新建子任务（MCP tools/call 参数）：
   `{"name":"teambition.task.create","arguments":{"projectId":"<项目ID>","content":"子任务标题","parentTaskId":"<父任务ID>"}}`
   CLI 调试：`tba raw teambition.task.create --args '{"projectId":"<项目ID>","content":"子任务标题","parentTaskId":"<父任务ID>"}'`
2. 把已有任务挂到父任务下：
   `tba raw teambition.task.update-parent --args '{"taskId":"<子任务ID>","targetId":"<父任务ID>"}'`
3. 查某父任务的子任务：
   `tba raw teambition.task.query --args '{"parentTaskId":"<父任务ID>"}'`
4. 从源任务批量派发子任务：
   `teambition.task.dispatch` 传 `taskId`、`projectId`、`executorIds`、`content`、`dispatchType:"subtask"`。

## 注意 / 不确定性

- MCP 总览页本身没写 subtask 字段；结论依据是连接后发现的工具目录（docs catalog 1.10.2）与 OpenAPI 文档，符合总览页说的"以连接后发现的工具为准"。
- `teambition.task.update-parent` 的 summary 写"当前不能脱离父任务"，但同返回的 contentMarkdown 写"不指定 --target-id 将任务变为独立任务（脱离父任务）"。两者矛盾；不要仅凭描述用不传 targetId 来脱离父任务，先实际查询/小范围验证。
- 通过 `teambition.docs.get path=task/create` 读取指南报 "documentation is unavailable"；但 `tools/teambition.task.create` 的工具文档完整可读。
- 联网检索时 Firecrawl 因代理/VPN 出口 IP 拒绝 keyless，fallback 到 Keenable；web 摘录为 Keenable 摘要，官方工具目录与 OpenAPI 页面为直接读取结果。
