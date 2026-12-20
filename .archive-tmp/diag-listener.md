# diag-listener：tba sub 常驻监听锁/PID 诊断

范围：只读排查。未改源码、未杀进程、未执行 `tba done/close/ask/refresh`，也未执行 `tba doctor`。

## 1. 锁与 PID 的位置、生成规则

结论：**只有 `src/cmds.rs` 的裸 `sub` 分支创建/使用这把锁；`aggregator.rs` 是回复聚合器，不参与 sub 锁。`store.rs` 只提供通用 OS 文件锁函数。**

- `src/cmds.rs:394-512` 是裸 `tba sub` 的常驻监听 `subagent_watch()`。
- `src/cmds.rs:409`：锁目录 `store.root.join("sub")`。
- `src/cmds.rs:413-415`：
  - `key = crate::ops::sub_key(&agent)`
  - `lock_path = <data>/sub/<key>.lock`
  - `pid_path = <data>/sub/<key>.pid`
  - 首次初始化标记：`ops.rs:1665-1673` 的 `<key>.sub-init`。
- 数据根 `store.root` 来自 `src/store.rs:132-136` → `src/config.rs:154-175`：优先 exe 同级 `data\`，不存在时回落 `%USERPROFILE%\tba\data`。当前 exe 是 `C:\Users\user\tba\tba.exe`，所以根是 `C:\Users\user\tba\data`。
- key 规则：
  - `src/ops.rs:1648-1656` `workspace_key()` = 当前 cwd 字符串经 Rust `DefaultHasher` 后取低 48 位的 16 进制。
  - `src/ops.rs:1658-1661` `sub_key(agent)` = `<workspace_key>-<agent>`。
  - agent 来自 `TBA_AGENT`，否则向上找 `.tba/session`，默认 `cli`（`src/ops.rs:133-179`）。
  - 当前 cwd=`D:\dev\mcp`，`.tba/session` 内容 `mcp`，所以 key=`3940a90a946a-mcp`。
- 实际文件：
  - `C:\Users\user\tba\data\sub\3940a90a946a-mcp.lock`
  - `C:\Users\user\tba\data\sub\3940a90a946a-mcp.pid`
  - `C:\Users\user\tba\data\sub\3940a90a946a-mcp.sub-init`
- 通用抢锁实现 `src/store.rs:576-587` `try_lock_path()`：`OpenOptions.create(true).write(true).truncate(false)` + `file.try_lock()`。失败即 `Err("另一个 tb 进程正占着...")`，不重试。`MemoryLock::drop` 解锁（`store.rs:91-100`）；进程退出时 OS 自动释放，所谓“僵尸 .lock 文件”本身不会永久占锁。
- `src/aggregator.rs:2` 只写 “WatchAggregator — 单进程聚合监听”，是 ask/wait 回复聚合；与 sub 锁无关。

## 2. 实际锁/PID 文件与进程状态

- `.lock`：0 字节，无内容；CreationTime/LastWriteTime 均为 `2026/11/23 1:28:30`。
- `.pid`：单行文本 `41660`；CreationTime/LastWriteTime 同 `2026/11/23 1:28:30`。
- `.sub-init`：`2026-11-22T12:14:46.719523600+08:00`（旧标记，非本次）。
- `.tba/session`=`mcp`；`.tba/project`=`6ae06170a7e3251f8323ead4`（后者不参与 key）。
- `Get-CimInstance Win32_Process -Filter "ProcessId=41660"`：**无记录**，PID 41660 当前不存在。
- `Get-CimInstance Win32_Process -Filter "Name='tba.exe'"` 当前只有一条：
  - PID `74084`，ParentProcessId `13996`，CreationDate `2026/11/23 1:26:36`
  - CommandLine `C:\Users\user\tba\tba.exe serve`
  - 当前没有 `tba.exe sub` 进程。
- 用 `FileShare.None` 只读探测两个文件：`.lock` 与 `.pid` 都是 `NO_OPEN_HANDLE`。即诊断时刻锁已释放，没有进程持有它。

## 3. 为什么报“锁被占、无有效 PID”

这句话只在 `src/cmds.rs:425-428` 打印：`store.try_lock_path()` 返回 `Err`。也就是说，报错瞬间 `.lock` 确实被另一个进程持有；同时 `kill_old_sub_by_pid()` 没能把持有者识别为可接管的旧 sub。

关键代码顺序：

1. `src/cmds.rs:416` 先调用 `kill_old_sub_by_pid(&pid_path)`。
2. `src/cmds.rs:420-429` 再 `try_lock_path`；失败就打印该错误并 `return Ok(())`，serve job 随之 completed。
3. `src/cmds.rs:431-433` **抢到锁之后才**把当前 PID 写进 `.pid`。
4. `kill_old_sub_by_pid` 在 `src/cmds.rs:1249-1268` 读 `.pid`；`1255` 还要求目标进程名 `tba.exe`、命令行匹配 `\bsub\b`、且不含 ` serve` / ` mortis`，才允许停掉。

因此最一致解释是**启动竞态**，不是“DSH 重启后 .lock 文件没清导致永久占用”：

- 用户那边已有/正在启动一条 `tba sub`（他看到的“一长串”）。
- lead 的 `serve_start()` 同时启动另一条 `tba sub`。
- 后者在 `416` 读 `.pid` 时，前者还没走到 `433` 写 PID，或读到的仍是上一次残留 PID；随后 `420` 抢锁失败，按设计秒退并打印“锁被占、无有效 PID”。
- `.lock`/`.pid` 时间戳同为 1:28:30，支持这一瞬间两条 sub 争用；当前 PID 41660 已不存在且无句柄持有 `.lock`，说明 OS 锁已经随进程退出释放，留下来的只是**过期的 .pid 内容**，不是仍被占的锁。

次要可能（当前无证据）：持锁者命令行被 `1255` 的过滤条件排除（例如包装进程 / 带 `serve` 字样的进程），导致 `kill_old_sub_by_pid` 拒杀。DSH 重启制造了并发/旧会话残留条件，但不是锁文件本身需要“清僵尸锁”。

## 4. 正常常驻时为什么会“一长串”，为什么像后台任务

会。裸 `sub` 不是静默循环：

- 启动即打印：`src/cmds.rs:434-435` “常驻监听已挂上…”；`442/444/447` ensure lead 成功/失败提示。
- 本工作区首次挂 sub：`src/cmds.rs:449-459` 会对 `进行中/待回复/已解决` 三列批量收尾，并把 `close_tasks_in_lists` 返回的**每条任务一行**打到 stderr（`src/ops.rs:1850-1889`，尤其 `1884-1885`）。任务多时这就是“一长串”的主要来源。
- 之后 `src/cmds.rs:466-511` 是无限循环，每轮都：
  - `reap_external_done` 结果逐条打印（`472-473`；`ops.rs:2071-2076`）；
  - `sweep` 结果逐条打印（`476-477`；`ops.rs:4312-4315` 等）；
  - 领到任务写 dispatch + HTTP wake 后打印 `494-500`；
  - 有待回复任务打印 `503-505`；查询失败打印 `506-507`。
- 空队列时 `SubPoll::Idle => {}`（`502`）不打印，然后 `510` sleep，继续监听；所以“长串”来自启动清理和事件输出，不代表监听器是一次性任务。

“像后台任务而非后台监听”是 DSH 展示文案问题：

- `dsh-tba-preset/tba-tool-serve.js:14-15` 实际命令是 `tba sub`，label `tba sub`；`172-175` 注册 job 时 `kind:"serve"`。
- 但工具输出 schema/返回值/渲染硬编码 `kind:"background"` 与 `started background serve ... (tba sub)`（`155`、`162`、`190`、`148`）。
- DSH UI 没有“后台监听”类别；ctx.jobs 统一显示“后台任务”，完成通知标题也是“后台任务状态更新”。详见 `.archive-tmp/diag-ui-kind.md:26-27, 47-49`。
- 所以用户看到“后台任务 + 一长串输出”是预期表象，不说明 tba sub 变成了普通后台 job。

## 5. 最小修复建议（未执行）

### 安全清锁/停旧监听并重挂

1. 先 `serve_list`：若有 running 且 label=`tba sub` 的 job，用 `serve_kill(job_id)` 停它。
2. 再核对 `Get-CimInstance Win32_Process -Filter "Name='tba.exe'"`；若 `.pid` 里的 PID 还活着且命令行确为 `tba.exe ... sub`，确认是孤儿监听后才停止；**不要动 PID 74084 的 `tba.exe serve`**（回复聚合器）。
3. 确认没有持锁进程后，删除过期 `C:\Users\user\tba\data\sub\3940a90a946a-mcp.pid`。`.lock` 文件无需删；`try_lock_path` 用 `OpenOptions.create(true)` 会重建。若仍想删 `.lock`，必须先在进程列表/句柄上确认无人持有。
4. 只调用一次 `tools.serve_start()`；`serve_list` 应持续显示 running，`serve_output` 应出现“常驻监听已挂上”。已有 running serve job 时不要补挂第二条。

### 代码上是否该自动清锁重挂

建议：**应该在“抢锁失败”分支做一次有界重试**，不要在 PID 失效时无条件删 `.lock`。

- 直接位置：`src/cmds.rs:425-429`。当前 `Err(_) => { eprintln!(...); return Ok(()); }` 太早结束。可在这里短等（例如 200-500ms）后重新读 `.pid`、再调用一次 `kill_old_sub_by_pid` 并重试 `try_lock_path`；最多 2-3 次后再打印原错误。
- 配套位置：`src/cmds.rs:416` 与 `src/cmds.rs:433` 的顺序造成“先查 PID、后写 PID”竞态；重试逻辑应放在 `420-429`，而不是把 PID 写提前到抢锁前（那会让后来者杀掉尚未持锁的进程，更危险）。
- `kill_old_sub_by_pid` 的进程校验在 `src/cmds.rs:1249-1268`，尤其 `1255`。若以后确认“包装进程持锁但命令行不含 sub/含 serve”是常态，可在这里增加按同工作区 key/进程树的安全识别；当前证据不足，不建议先改。
- 单测可加在 `src/cmds.rs:3235-3272` 附近：模拟第二个 sub 在首个 sub 写 PID 前读空 `.pid`，断言有界重试后第二个能接管或明确失败，而不是立刻把 successful listener 误判为“无法接管”。

## 判定

本次失败的近因是 `try_lock_path` 在并发启动时失败；过期的是 `.pid`，不是 OS 文件锁。DSH 重启/双路启动制造了竞态。当前状态（PID 41660 不存在、无句柄持有 lock、仅有 `tba.exe serve` 74084）已经可以安全按上述步骤重挂。

REPORT=D:\dev\mcp\.archive-tmp\diag-listener.md; claim=none; status=ok