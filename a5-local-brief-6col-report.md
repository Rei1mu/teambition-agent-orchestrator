# a5: 本地 brief 通道 + 已解决改进行态 + 6 列看板

task_id: 6b05a30476f318240a66d273
项目: 6ae06170a7e3251f8323ead4 (tba-cli, D:\dev\mcp)

## A) brief 注入改本地通道

### 数据流（新）
- `tba task new --tag aN --title "<标题>" --text "<简报正文>"`：建任务时 note 留空（Teambition 备注回归纯报告槽），完整简报由 `subagent_brief()` 拼好后写本地 `data/briefs/<task_id>.md`（原子写：tmp + rename）。stdout 只出一行 `DISPATCH aN <task_id>`。
- 删除 `tba sub <id> --tag aN` 派活分支：`tba sub` 不再接 --tag 派活，也不再按 task_id 单条派活；给 --tag 或 target 都报「已退役，改用 tba task new」。裸 `tba sub` 仍是常驻监听。
- bridge（dsh-tba-bridge/index.js）：`readBriefFromNote()`（spawn `tba get report`）改为 `readLocalBrief(taskId)`，直接 `readFileSync(data/briefs/<task_id>.md)`；task_id 先过安全字符过滤防路径穿越。文件不存在/空 = error → DELEGATION_DENY。DELEGATION_DENY 文案改为提示 `tba task new --tag aN --text` + 本地 brief。
- 清理：子代理 `ask <id> --done --text "<报告>"` 写入报告时调 `remove_local_brief(task_id)` 清掉 brief 文件；下次 `task new` 同 task_id 再派活时覆盖写。Teambition 备注只放报告，`tba get report <task_id>` 读回的仍是纯报告。
- 同步：repo 源、`C:\Users\user\tba\presets\dsh-tba-bridge\index.js`、profile 的 node_modules 副本三份 SHA-256 一致。未部署任何 exe。

### 改动函数清单
- src/ops.rs: `briefs_dir` / `brief_path` / `write_local_brief` / `remove_local_brief`（新增）；`task_new`（note 留空、写本地 brief）；`ask_with_report`（写报告后清 brief）；`subagent_brief` 文案内 `subagent_workflow_text`（从本地 brief 读）；`ENTRY_BODY` / `subagent_brief` 主代理那行 / `workflow_text` 两处开工文案（派活口径改 task new）；`lead_task_id_for_parent`（B 项简化）。
- src/cmds.rs: 删 `write_subagent_brief`（及测试 `write_subagent_brief_rejects_non_agent_tag` 换成 `local_brief_file_roundtrip_and_cleanup`）；Cmd::Sub 分支删派活逻辑；Cmd::Task new 输出改单行 DISPATCH；测试注释同步。
- src/main.rs: Cmd::Sub 的 --tag 字段注释更新。
- dsh-tba-bridge/index.js: `parseDispatchTaskId`（注释更新）；`readBriefFromNote` → `readLocalBrief`；`DELEGATION_DENY` 常量；tools/pre-execute 调用点。

## B) 已解决 = 进行态

- `stage_kind()`（src/ops.rs）：STAGE_DONE 由 `end` 改 `unset`，注释说明「已解决仍可挂子任务，只有已完成才是 end」。Teambition 工作流状态类型设置就是 tfsJson 的 kind 字段（`create_stage` / `ensure_stages` / `ensure_state` 共用 stage_kind）；老项目里已解决的 kind 不会自动回改（ensure_stages 只补缺不纠偏），但新建/重建项目按新口径建。
- `lead_task_id_for_parent()`：a4 的「lead 已解决就重建」兜底简化为「本地无 claim / 已完成才重建」；已解决 lead 直接复用（现可挂子任务）。单测 `lead_task_id_for_parent_refreshes_done_lead` 改为 `lead_task_id_for_parent_reuses_done_lead_and_rebuilds_missing`。
- 测试 `skill_and_mem_states_are_end_kind`：STAGE_DONE 断言改 unset；MCP stub 的 `taskflowstatus_list` fixture 里 s-done 改 unset。

## C) 6 列看板（未完成/进行中/待回复/已解决/已完成/记忆）

工作区此前已由前序任务写好 config 常量（DEFAULT_TASKLIST_MEMORY / TASKLIST_WANT 6 项 / tasklist_memory 字段 / tasklists_ready 测试），本轮补齐初始化路径的一致性：
- src/config.rs：`TASKLIST_WANT` / `tasklists_ready` / `Config.tasklist_memory` 已是 6 列口径（复核无误，未改）。
- src/ops.rs：`ensure_tasklists` 已按 TASKLIST_WANT 补 6 列（复核无误）；`tasklist_guidance` 已是 6 列文案（复核无误）。
- src/cmds.rs: `Cmd::Init` 加 `cfg.tasklist_memory` 归一化 + 6 列注释；`Cmd::EnsureProject` 补 SKILL_STATE / 6 列 ensure_tasklists + `tasklist_guidance` 引导 + 工作流状态数打印；Cmd::Create/Cmd::Go 注释 5→6 列。
- src/create.rs: `create()` 已 ensure_tasklists（复核无误，注释已标 6 列）。
- mem / skill 任务落「记忆」列：`memory_append` / `memory_import` 用 `cfg.tasklist_memory`（前序已有，复核无误）。

## 验证

MSVC 环境（PATH 前置 VS MSVC bin，LIB 设 MSVC lib + D:\d\winsdk_libs）：

`cargo +stable-x86_64-pc-windows-msvc test --offline` 末 5 行：
```
test result: ok. 256 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.08s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-c2efdcc2f90110f3.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

`cargo +stable-x86_64-pc-windows-msvc build --release --offline` 末 5 行：
```
    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis

warning: `tba-cli` (bin "tba") generated 13 warnings
    Finished `release` profile [optimized] target(s) in 15.60s
BUILD_MARKER_DONE
```

其他：
- `node --check dsh-tba-bridge/index.js` → EXIT=0；三份 bridge 副本 SHA-256 一致。
- 13 条 warning 均为改动前既有 dead_code（ui/preset/ops 旧函数），无新增 unused import/variable。
- 未部署 exe：target/release/tba.exe 未复制到 C:\Users\user\tba\。只有 bridge JS bundle 三份同步。

## 注意事项 / 未做

- 老项目里已存在的「已解决」工作流状态 kind 仍是 end，ensure_stages 不纠偏（只补缺）。要让老项目也变成 unset，需单独做「kind 纠偏」逻辑或重建项目；本轮按「新建/重建项目」口径实现。
- Cargo.toml 版本未 bump，工作区 AGENTS.md 自动块仍是 v0.2.88；派活口径要进生成的 AGENTS.md，需下次发版 bump 版本后自动刷新。
