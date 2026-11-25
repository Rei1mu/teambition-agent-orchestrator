# Teambition 工作流状态 kind 修改调研（a7 / 6b05a7cc61345cbd6eb3d687）

调研时间：2026-11-24。只读调研，未改代码。

## 1. 结论摘要

- Teambition **有**就地修改已有工作流状态类型的官方 API：`PUT /v3/project/{projectId}/taskflowstatus/{tfsId}/kind`，body 为 `{"kind":"start"|"end"|"unset"}`，按 tfsId 改，**状态 ID 不变**。
- 当前 tba 接的 MCP 工具集（163 个）**没有**暴露这个 kind 更新工具；能用的相关工具只有 `teambition.project.taskflow-update`（tfsJson upsert/remove）和 `teambition.task.update-status`（改任务所在状态）。
- `taskflow-update` 的文档明确写着「修改既有状态使用 `_id`」，所以可用 `tfsJson={"upsert":[{"_id":"<tfsId>","name":"已解决","kind":"unset","pos":327680}]}` 走就地改 kind，保留 ID。这是当前工程里最可行的修法。
- 代码里 `stage_kind()` 已经把 `已解决` 定成 `unset`，但 `ensure_stages()` 只补缺失状态、**不校正已有状态的 kind**，所以老项目 `已解决` 仍是 `end`。实测当前项目 `6ae06170a7e3251f8323ead4` 的 `已解决` 状态 id=`6ae0617bbc0fffdf71c576c3`、`kind=unset`（a8 实测，id 未变）。

## 2. 官方 API 与请求字段

### 2.1 改状态类型（核心）

来源：https://open.teambition.com/docs/apis/6437eaa1912d20d3b56858e6 （文档最后更新 2026-09-22）

- Method / URL：`PUT https://open.teambition.com/api/v3/project/{projectId}/taskflowstatus/{tfsId}/kind`
- 类型：oapi；权限：`tb-core:project.taskflowstatus:update`
- 请求头：`x-operator-id`（操作者ID）、`Authorization: Bearer <appAccessToken>`、`X-Tenant-Id`（企业ID）、`X-Tenant-Type: organization`
- 路径参数：`projectId`（项目ID）、`tfsId`（工作流状态ID）
- 请求体：`object{ kind: string }`；`kind` 取值仅 `start` / `end` / `unset`
- 响应 200：`result{ id }` + `code` + `errorMessage` + `requestId`
- **是否支持修改已有状态：支持**。接口按 tfsId 直接改 kind，不涉及新建/删除，状态 ID 和已挂任务不受影响。

### 2.2 同族 API（SDK 索引）

来源：https://github.com/teambition/openapi-sdk-golang 、 https://www.npmjs.com/package/@tng/teambition-openapi-sdk

- `POST /v3/project/{projectId}/taskflowstatus/create` 创建项目工作流状态
- `POST /v3/project/{projectId}/taskflowstatus/{tfsId}/delete` 删除项目工作流状态
- `PUT /v3/project/{projectId}/taskflowstatus/{tfsId}/move` 改位置（pos）
- `POST /v3/project/{projectId}/taskflowstatus/{tfsId}/executor/update` 改流转角色
- `PUT /v3/task/{taskId}/taskflowstatus` 改任务所在状态（与上者不同：这是任务流转，不是改状态定义）

### 2.3 kind 三态定义（钉钉开放平台镜像）

- https://open.dingtalk.com/document/development/search-task-workflow-status ：`start: 开始 / end: 结束 / unset: 未设置`
- https://open.dingtalk.com/document/orgapp/update-task-workflow-status ：更新任务工作流状态，需「项目应用任务写权限」，body 为 `taskflowStatusId` + `tfsUpdateNote`；注意这是**任务**改状态，不是改状态定义。
- https://open.teambition.com/docs/apis/6321c6d2912d20d3b5a4a844 ：`UpdateTaskStatusV3`。

### 2.4 注意事项

1. kind 只有三态；`unset` 表示未设置/进行中，不是结束态。状态为 `end` 的任务会被算作 `isDone=true`，改 `unset` 后这些任务不再计入已完成。
2. 一个任务流只能有一个 `start`（代码实测错误 `ShouldOnlyOneStartStatus`）；`end` 可以有多个。当前项目里 `已完成`、`已解决`、`setting`、`skill`、`mem` 五个都是 `end`，只有 `未完成` 是 `start`。
3. Teambition 只允许把任务**建在 start 状态**（`taskflowstatus should be start kind`），所以 `未完成` 不能随便改 kind。
4. 改 kind 影响的是状态定义，不自动迁移任务；但已挂任务仍指向同一 tfsId，因此就地改 kind 比 remove+upsert 安全得多。
5. `taskflow-update` 在 MCP 里被标为高风险操作（涉及状态删除），调用前需用户确认；只改 kind 也应遵守这一提示。
6. 本环境的 modsearch：Firecrawl keyless 因代理 IP 被拒，实际由 Keenable 检索/抓取；上述官方文档页抓取成功，Keenable 为云阅读器提取的 markdown。

## 3. 当前代码现状（src/ops.rs）

| 位置 | 现状 |
|---|---|
| L179-202 `stage_kind()` | `STAGE_DOING | STAGE_WAIT | STAGE_DONE => "unset"`；`STAGE_CLOSED` 落到 `_ => "end"`；`SKILL_STATE | MEMORY_STATE => "end"`。**目标定义已经是 unset**。 |
| L643-665 `ensure_stages()` | 遍历 `ALL_STAGES`，`if stages.iter().any(|s| s.name == want) { continue; }` —— 只建缺失的，已存在但 kind 不对的**直接跳过，不做对账**。这是老项目没被修好的根因。 |
| L595-633 `create_stage()` | 用 `project.taskflow-update` 的 `tfsJson.upsert` 建状态；`remove_id` 非空时同时放 `remove`。按注释「服务端 upsert 同名会报 exists」，改 kind 走 remove+upsert，**会换掉 tfsId**。 |
| L737-748 `ensure_state()` | 只对 skill/mem 这类用途状态做 kind 迁移，发现 kind 落后时 remove+upsert 换 id；**不覆盖 ALL_STAGES**，所以救不了 `已解决`。 |
| L953/L1115/L788 | 任务创建、流转、TQL 查询都按 `taskflowstatusId` 引用状态。remove+upsert 换 id 会让老任务指向不存在的状态。 |
| L750-769 `create_marked_task()` | 新任务只能建在 start，再 `move_task_if_changed` 挪到目标状态。 |

实测（只读）：`tba raw teambition.project.tfs-query --args '{"projectId":"6ae06170a7e3251f8323ead4"}'` 返回 `{"name":"已解决","id":"6ae0617bbc0fffdf71c576c3","kind":"end"}`，与用户反馈一致。

## 4. 可行修法（方案，不改代码）

### 方案 A（推荐）：在 ensure_stages 里做 kind 对账，用 tfsJson 带 `_id` 就地改

1. 工具层：`ToolMap` 无需新增工具，复用 `create_stage` 已解析的 `teambition.project.taskflow-update`（config.toml 的 `tool_overrides.create_stage` 可覆盖）。
2. 新增一个 `set_stage_kind(project_id, tf, stage: &StageInfo, kind: &str)`：
~~~json
{"projectId": "<pid>", "taskflowId": "<tf>",
 "tfsJson": "{\"upsert\":[{\"_id\":\"<tfsId>\",\"name\":\"<原名>\",\"kind\":\"unset\",\"pos\":<原pos>}]}"}
~~~
   依据：MCP 工具文档 `teambition://docs/tools/teambition.project.taskflow-update` 写明「修改既有状态使用 `_id`」，并提示排序用 `_id + pos`，仅交换数组顺序无效。
3. `ensure_stages()` 改为：对已存在的阶段也算一次 `want = stage_kind(want, has_start)`；若 `s.kind != want` 就调用 `set_stage_kind`（仅对 `STAGE_DONE` 这类需要迁移的，且不要动 skill/mem/setting）。改完重新 `list_stages()` 回读确认。
4. 保留 `has_start` 判断：若别的状态已占 start，不要把 `未完成` 改成 start。
5. 优点：tfsId 不变，老任务引用不悬空；幂等；只动一个字段。
6. 风险：`_id` upsert 改 kind 是依据工具文档推断（文档只明确 `_id` 用于修改既有状态与排序），**需在测试项目先试一次并回读**；若服务端拒绝，退回方案 C。

### 方案 B（兜底，不推荐）：remove + upsert 重建

沿用 `ensure_state()` 的做法：`create_stage(pid, tf, "已解决", "unset", Some(old_id))`。
缺点：tfsId 变化；所有指向旧 id 的任务（TQL、create、move）会悬空，必须先把这些任务批量迁到 `已完成` 或 `进行中`，重建后再迁回，风险高。老项目已有大量任务时尤其危险。

### 方案 C（保留）：tba 直连官方 OAPI

给 tba 加一个 raw OAPI 封装，用现有 token 调 `PUT /v3/project/{pid}/taskflowstatus/{tfsId}/kind`，body `{"kind":"unset"}`。这是官方文档支持的最干净路径，但 tba 当前所有调用都走 MCP，加直连通道工程量大；仅当方案 A 实测不生效时采用。

### 验证步骤（改代码后）

1. `tba raw teambition.project.tfs-query --args '{"projectId":"6ae06170a7e3251f8323ead4"}'` → 确认 `已解决.kind` 从 `end` 变为 `unset`，且 id 不变。
2. 重跑 `tba init` / `tba ensure-project` 两次 → 幂等，不再反复重建状态、无 `exists` 报错。
3. 建一条 `已解决` 状态任务，再给它派子任务 → 服务端不再因「父状态是 end」拒绝。
4. 确认 `已完成` 仍是 `end`、`未完成` 仍是唯一 `start`、skill/mem 未受影响。

## 5. a8 实施记录（2026-11-24）

已按方案 A 落地，`ensure_stages()` 现在对固定的 5 个阶段做 kind 对账：

- `stage_kind_change()` 判断已存在阶段是否需要改；只处理 `ALL_STAGES`，`skill` / `mem` / `setting` 不动；当前是 `start` 的一律保留。
- `set_stage_kind()` 复用 `taskflow-update` 的 `tfsJson.upsert`，`_id` + `name` + `kind` + 原 `pos` 一起回传，不进 `remove`，tfsId 不变。
- `StageInfo.pos` 保留服务端排序值；mock 没 pos 时省略该字段。
- 有创建或校正时，重新 `list_stages()` 回读；kind 仍不符就返回错误，不再悄悄吞掉。
- 实测把当前项目 `已解决` 从 `end` 改为 `unset`：工具返回 `code=200`，回读 id 仍为 `6ae0617bbc0fffdf71c576c3`、kind 已为 `unset`；`未完成` 仍是唯一 `start`，`已完成` / `setting` / `skill` / `mem` 仍是 `end`。
- 本次是用户任务里明确指定的当前项目改动；`taskflow-update` 在工具清单里标为高风险，实际 MCP 调用未触发确认拦截，未做任何绕过。

## 6. 来源链接

1. 官方「更新项目工作流状态」API（核心）：https://open.teambition.com/docs/apis/6437eaa1912d20d3b56858e6
2. 官方 Golang SDK API 索引（含 UpdateTaskFlowStatusTypeV3）：https://github.com/teambition/openapi-sdk-golang
3. npm SDK 索引：https://www.npmjs.com/package/@tng/teambition-openapi-sdk
4. 钉钉开放平台 kind 三态定义：https://open.dingtalk.com/document/development/search-task-workflow-status
5. 钉钉开放平台「更新任务工作流状态」：https://open.dingtalk.com/document/orgapp/update-task-workflow-status
6. 钉钉事件（taskflowstatus.update，tfsId 字段）：https://open.dingtalk.com/document/development/teamposition-task-update-event
7. 本地工具文档：`tba raw teambition.docs.get --args '{"path":"tools/teambition.project.taskflow-update"}'`（`tfsJson` 支持 `upsert` 带 `_id` 修改既有状态）