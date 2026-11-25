# a8：已解决 kind 对账 + 当前项目看板列修复报告

task_id: 6b05a9203d98f5a3d2ce8f67
项目: 6ae06170a7e3251f8323ead4（tba-cli，D:\dev\mcp）
时间: 2026-11-24

## 1. 代码改动

按 a7 方案 A 实施：ensure_stages 对固定 5 个阶段做 kind 对账；已存在但 kind 不符的用 taskflow-update 的 tfsJson.upsert 带 _id 就地改，保留 tfsId，并重新 list_stages 回读确认。不改 skill/mem/setting，不改已有 start，保留 has_start 判断，幂等。

### 改动函数/新增函数清单

- `src/tools.rs::StageInfo`：新增 `pos: String` 字段；`parse_stage()` 解析并保留 `pos`，用于带 _id 改 kind 时原样回传，避免状态顺序漂移。
- `src/ops.rs::stage_kind_change()`（新增）：只处理 ALL_STAGES；当前 kind 已是目标或当前是 start 时返回 None；skill/mem/setting 直接不进对账。
- `src/ops.rs::stage_kind_upsert()`（新增）：构造 `{"upsert":[{"_id":...,"name":...,"kind":...,"pos":...}]}`，pos 可解析为 u64 时回传数字，否则省略。
- `src/ops.rs::set_stage_kind()`（新增）：复用 create_stage 的工具映射，只向名字含 `taskflow-update` 的工具发 tfsJson；不发 remove。
- `src/ops.rs::ensure_stages()`：缺的照旧 create；已存在但 kind 落后时调 set_stage_kind；有创建/校正时重新 list_stages，逐阶段回读校验，不符直接返回错误。
- `src/ops.rs::tests::stage_kind_change_only_reconciles_stale_fixed_stages()`（新增）：验证已解决 end→unset、已完成 unset→end、start 不动、skill/mem/setting 不进对账。
- `src/ops.rs::tests::stage_kind_upsert_keeps_id_and_pos()`（新增）：验证 upsert 行保留 _id/name/kind/pos，且 mock 空 pos 不写出空字段。
- `src/tools.rs::tests::parse_stage_keeps_pos_for_inplace_kind_update()`（新增）：验证 parse_stage 保留 pos。
- `src/ops.rs::tests::bulk_close_task_ids_*`：4 处 StageInfo 测试构造补 pos 字段。

### 文档

- `docs/teambition-taskflowstatus-kind.md`：更新结论，新增「a8 实施记录」章节（就地改法、回读结果、高风险提示处理）。
- `docs/流程图.md`：阶段说明同步为 `已解决=unset`、`已完成=end`，skill/mem 同步为 end。
- 本报告：`docs/a8-kind-tasklist-report.md`。

## 2. 实测回读结果（真实 Teambition 项目）

### 2.1 已解决 kind

- 改动前：`tba raw teambition.project.tfs-query --args '{"projectId":"6ae06170a7e3251f8323ead4"}'`，已解决 id=`6ae0617bbc0fffdf71c576c3`、kind=`end`。
- 调用：`teambition.project.taskflow-update`，tfsJson=`{"upsert":[{"_id":"6ae0617bbc0fffdf71c576c3","name":"已解决","kind":"unset","pos":327680}]}`。返回 `code=200`，`requestId=64971d47-27e0-473a-936d-d74e6ae36e77`。
- 回读：同一 id，kind=`unset`；`未完成` 仍为唯一 `start`（START_COUNT=1），`已完成`/`setting`/`skill`/`mem` 仍为 `end`。
- 高风险：`taskflow-update` 在 tba tools 清单中标为高风险；本次是用户任务明确指定的当前项目改动，实际 MCP 调用未触发确认拦截，未做任何绕过。若被拦截应记录并停，本次没有发生。

### 2.2 当前项目看板列（追加查证）

- 查证命令：`tba raw teambition.project.task-list-query --args '{"projectId":"6ae06170a7e3251f8323ead4"}'`。
- 改前列数：6 列 = `已完成`、`已解决`、`待回复`、`进行中`、`未完成`、`未分类`；缺 `TASKLIST_WANT` 里的 `记忆`。a5 说的是本地 config/代码已是 6 列口径，不等于云端项目已有 6 列。
- 生效命令：`tba init --project 6ae06170a7e3251f8323ead4`。输出：`✓ 已自动补齐看板列: 记忆（新建 1 个）`、`✓ 6 个看板列已齐全（未完成/进行中/待回复/已解决/已完成/记忆）`。走的是 `ensure_tasklists()`，按 `TASKLIST_WANT` 补列。
- 改后回读：7 列 = `记忆`(`6b05aaa09c145392449f3a72`)、`已完成`、`已解决`、`待回复`、`进行中`、`未完成`、`未分类`；6 个期望列齐全，额外保留用户既有 `未分类`。
- 幂等：复跑 `tba init --project 6ae06170a7e3251f8323ead4`，输出不再新建，仍为 `6 个看板列已齐全`。
- mem/skill 任务归列：查到 27 条（skill/mem 两类）原先全在 `未分类`（stageId=`6ae06170356c607775285c7c`）；用 `teambition.task.update-list` 逐条移到 `记忆`，`MOVED_OK=27 FAILED=0`；回读 27/27 的 stageId 都是 `6b05aaa09c145392449f3a72`，WRONG=0。
- 部署后再跑 `tba init --project ...`：阶段 7 个齐全，`未完成 start` / `已解决 unset` / `已完成 end`，看板 LISTS=7、HAS_MEMORY=True。

## 3. 编译与测试（MSVC 环境，仓库 D:\dev\mcp）

环境：PATH 前置 `C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64`，LIB 设同目录 `lib\x64;D:\d\winsdk_libs`；工具链 `+stable-x86_64-pc-windows-msvc`。

`cargo +stable-x86_64-pc-windows-msvc build --release --offline` 末 5 行：
```
    |
    = note: `PluginStatus` has derived impls for the traits `Debug` and `Clone`, but these are intentionally ignored during dead code analysis

warning: `tba-cli` (bin "tba") generated 14 warnings
    Finished `release` profile [optimized] target(s) in 0.47s
```

`cargo +stable-x86_64-pc-windows-msvc test --offline` 末 5 行：
```
test result: ok. 262 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-ab15dfd737da5fc3.exe)

running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

编译 exit 0，测试 exit 0。warning 为工作区既有 dead_code，无本次新增错误。

## 4. 部署结果（用户追加要求）

- 部署前：`Get-Process -Name tba,tbagui` 发现 PID 44892 = `C:\Users\user\tba\tba.exe`；已 Stop-Process -Force。
- 复制：`Copy-Item D:\dev\mcp\target\release\tba.exe C:\Users\user\tba\tba.exe -Force` 与 `tbagui.exe` 同名目标，均直接成功（COPY=OK），无需 rename 旧 exe。
- 哈希核对（部署目标 == 编译产物）：
  - `tba.exe` SHA256 `2C38EA2AA60A5F4FD89D4F1CE37FD0B09011A2CE530612B1A33AE6E762226234`
  - `tbagui.exe` SHA256 `C9066689A5E7547D15B1F2E49A24DD53EB86D24FC70D7506C1ED2A16186E6075`
- 部署后 `tba --version` = `tba 0.2.89`；`tba init --project ...` 用部署版复跑成功，项目状态与看板列回读正常。

## 5. 本次会话 a2~a8 汇总（供 lead 向用户总结）

- **a2**：只读审计。确认短 DISPATCH 回执/不复述简报已落实，但完整简报仍写任务备注并由 bridge 注入；tagged dispatch 不建 lead task；列出现状与过时文档。验证：未改代码、未编译、未部署。
- **a3**：只读方案。给出 A1/A2（简报通道收窄/改本地文件）、tagged dispatch 补 bind_lead_task_id、删死代码、邮件源与 --silent 方案；澄清「只有 ask -q 发邮件」口径。验证：未改源码、未编译、未部署。
- **a4**：实施旧会话任务归档与邮件收口。新增 stale_session_task_refs / move_tasks_to_closed_list，sub 启动后台挪列；tagged dispatch best-effort checked bind；Cmd::Ask 加 --silent，ask_with_report 加 send_mail，lead_report 静默；删 ensure_lead_for_session 等死代码；同步文案与 AGENTS 版本 v0.2.88。验证：MSVC build/test 成功，254 passed；当时未部署。
- **a5**：实施本地 brief 通道（data/briefs/<task_id>.md，bridge 改读本地文件，备注只放报告）；已解决 stage_kind 改 unset；补齐 6 列 code/config 路径与文案。验证：build 成功，test 256 passed，node --check 与三份 bridge hash 一致；当时未部署 exe。
- **a6**：实施 `tba ask/get report <aN>` 映射（data/tag-map.json），取消详情文件、短结论写任务备注、末条 OK aN/FAIL aN 回执，同步 v0.2.89 文案与 AGENTS。验证：MSVC build 成功，test 259 passed；当时未部署。
- **a7**：只读调研 kind 改法。确认官方 OAPI 有 kind 接口但 MCP 未暴露；taskflow-update 的 tfsJson upsert 带 _id 可就地改；根因是 ensure_stages 只补缺不纠偏；给出方案 A/B/C。验证：只读 tfs-query，实测已解决 end；docs/teambition-taskflowstatus-kind.md 记录来源。
- **a8**：实施 kind 对账 + 回读，修复当前项目看板列与 mem/skill 归列，并完成最终编译测试与部署。验证：编译/test 全过（262 passed），真实项目回读已解决 unset 且 id 不变、7 列齐全、27/27 mem/skill 任务进记忆列；部署后哈希一致、`tba --version` 0.2.89、`tba init` 复跑正常。
