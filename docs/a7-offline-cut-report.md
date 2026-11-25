# a7 offline-cut 详情

task_id: offline-cut
tag: a7
项目: D:\dev\mcp

## 简报来源说明

注入到 prompt 的简报是 a6 / note-refactor 的内容，与本次派活不符；按 DISPATCH 行
`DISPATCH a7 offline-cut C:\Users\user\tba\data\dispatch\a7-offline-cut.json`
读取 dispatch 文件，以其中「a7: 删除离线模式」为真任务。未改动 note / bridge / tag / state / ask_at。

## 目标

删除全局离线模式（config.toml 的 offline、TBA_OFFLINE、窗口离线开关）；tba 一律走联网路径。
本地缓存文件与命令本身保留，只是不再有「离线模式」概念和开关。

## 改动清单

### src/config.rs
- 删除 Config.offline 字段及整段「离线模式」注释。
- Default::default() 删除 `offline: false`。
- 删除 Config::offline() 方法（含 TBA_OFFLINE 环境变量解析）。
- 测试 `offline_flag_roundtrips_in_toml` 改为 `legacy_config_gets_tasklist_memory_default`，
  保留老 config 缺 tasklist_memory 时默认「记忆」的覆盖，不再写/读 offline 字段。

### src/ops.rs
- 删除 OFFLINE_ERR 常量及注释（原 ~53-58）。
- Ctx::new 删除离线闸口（原 ~365-370），所有需要云端的操作直接走 Tb::new。
- normalize_unfinished_lists / close_done_tasks_to_closed_list 的 Ctx 失败分支
  由 format!(..., OFFLINE_ERR) 改为 format!(..., {e})，保留真实错误诊断。
- skill 缓存相关注释去离线措辞（原 ~5321/5353-5354/5362/5384）。
- test_mcp_stub 删除 `cfg.offline = false;`。
- 三处「离线」注释改为「单测」「接口不返回 parentTaskId」「无网络回归」。
- 未碰 a5（state/ask_at/tag）与 a6（note / 文案 / bridge）区域。

### src/cmds.rs
- subagent_watch 删除 OFFLINE_ERR 守卫（原 ~525-527）。
- Cmd::Projects 删除离线读缓存早退分支（原 ~1673-1685），统一 Ctx::new + list_projects。
- Cmd::Skills / Cmd::Skill 删除离线读缓存分支（原 ~1849-1860 / ~1879-1884），统一 list_skills。
- 一处注释「离线也能断言」改「单测里也能断言」。

### src/aggregator.rs
- run_aggregator 删除离线早退（原 ~77-82），回复聚合器始终启动。

### src/create.rs
- scan() 去掉 offline 分支，统一 Ctx::new + list_projects；未核对文案改为
  「未核对（连不上 Teambition）」。

### src/ui.rs
- 删除 App.offline 字段、App::new 的 offline 读取与状态分支、needs_token 改为只看 token。
- 接入项目页：去掉 offline 变量、离线告警改为纯登录告警、can 条件去掉 !offline。
- reload_projects / load_skills 删除离线早退分支，统一联网刷新。
- 侧栏与顶栏删除「离线」橙色标记；刷新按钮固定「刷新」；重新登录按钮不再置灰。
- 下载 skill+mem 按钮只按 busy 置灰，hover 文案去离线措辞。
- draw_tb_skills：说明文字固定云端口径、空列表固定「没有 tb skill。」、
  编辑/删除/新建按钮改为普通 button，去掉置灰与离线 hover。
- draw_settings 删除 TBA_OFFLINE 复选框、环境变量提示与在线/离线状态切换块，
  保留一行「在线：联网读写 Teambition。」。

### 文档
- AGENTS.md：删除「**离线模式**：config.toml 的 offline = true ...」整段（该段是手写区，
  不在 ops.rs 生成的 begin/end 块内）。
- docs/REFERENCE.md：删除「## 离线模式（不用 Teambition）」整节（含 TBA_OFFLINE 示例、
  缓存表格、设置页开关说明），并把「离线则标未核对」改为「连不上时标未核对，不拦流程」。
- docs/流程图.md：grep 无离线内容，无需删。

## 有意保留（非本次范围）

- `--off` 是命令级「直连模式」（tba go/ask/wait 不碰 Teambition），与全局 offline 开关是两套东西；
  简报删除范围未列 main.rs / cmds.rs 的 --off 路径，故保留。README.md 的「离线直连 ... tba go -off」同理由未动。
- src/caps.rs:450/477/478 的 `--offline` 是 cargo 的离线编译参数，不是 tba 开关，保留。
- src/events.rs 与 ops.rs strip_reply_noise 测试里的「离线模式」字符串只是测试语料，保留。
- AGENTS - 副本.md 是备份文件，未动。

## 验证

- 命令：`cargo +stable-x86_64-pc-windows-msvc test --offline`（MSVC PATH/LIB 已设置，D:\dev\mcp）。
- 结果：`test result: ok. 252 passed; 0 failed; 0 ignored`；tbagui 0 tests ok；exitCode 0。
- 编译警告 2 条，均与本次改动无关：store.rs 的 beat_claim / session_age never used、
  ui.rs 的 auto_clear_on_sub never used（并发改动带入，未处理）。
- grep `offline(\)|OFFLINE_ERR|TBA_OFFLINE|cfg\.offline|pub offline|\.offline\b` on src/ → 0 命中。
- 未部署 exe；未跑 tba note/ask。
