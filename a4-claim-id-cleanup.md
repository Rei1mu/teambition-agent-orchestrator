# a4: claim_id A 类清理报告

## 结论

A 类清理完成。`cargo +stable-x86_64-pc-windows-msvc test --offline` 全过：**251 passed / 0 failed**。
严格未碰 B 类、C 类；未改 `claim_id: task_id.clone()`、Claim 主键签名、持久化路径、ask/wait/finish/release/resume 等本地状态逻辑。

## 改动明细

### 1. store.rs
- 删除死代码 `pub fn new_id(prefix: &str) -> String` 及其局部 counter/时间逻辑。
- 全仓 grep `new_id` 为 0；无关联测试需要删除。

### 2. events.rs（Event 字段纯改名 + 旧 jsonl 兼容）
- `Event.claim_id` → `Event.task_id`，加 `#[serde(alias = "claim_id")]`：旧 `events.jsonl` 里的 `claim_id` 键仍可读，新写入改为 `task_id`。
- `append()` / `recent()` 参数名同步为 `task_id`，过滤逻辑改为 `e.task_id`。
- 测试同步：字段断言用 `task_id`；旧行测试新增 `all[0].task_id == "clm-old"`，验证 alias 生效。
- 调用点中 Event 字段读取同步：`aggregator.rs` 的 `e.claim_id` → `e.task_id`（评论去重键 / 测试断言），`cmds.rs` 的 `&e.claim_id` → `&e.task_id`。
- **未改** `notify(store, claim_id, task_id, ...)` 签名及 events::append 传入值；那是 C 类双 ID 主干，按禁令保留。

### 3. ops.rs（wake 参数名）
- `write_wake_request` 首参 `claim_id` → `task_id`，内部转传 `post_wake_request` 也同步。
- `post_wake_request` / `wake_payload` / `wake_session_id` / `wake_role` 经核对已是 `task_id`，无需改动。
- 调用点无需改：现有调用本就传 task_id 或历史 marker ID；改名不改变任何值/行为。

### 4. mcp_server.rs
- 删除 `arg_str(args, "claim_id")` fallback；`arg_task_id()` 现在只读 `task_id`。
- 未动 `release` 里的 `&c.claim_id`（Claim 主键，C 类）。

### 5. mail.rs / ui.rs（文案与测试）
- mail.rs：3 处 `<claim_id>` → `<task_id>`（注释、测试 raw 串、断言），marker 注释中的 `claim_id` → `task_id`。
- ui.rs：把 `"claim_id"` 从「禁止出现」检查项移除，改为「必须出现」的 `"task_id"` 检查项；保留 `ask <task_id>` / `events <task_id>` 与 `beat <task_id>` 禁项。
- ops.rs 里残留的 `<claim_id>` 是旧入口文件迁移夹具/历史 marker 注释（8568/8661/8674/8681/8711/8984），属于 B/C 兼容测试或注释，未在本次 A 类范围内，保持不动。

### 6. beat() / sweep()
- **保留签名不动，保留调用点**。
- `beat()`：仍有实际调用点 `src/ops.rs:4798`，位于 B 类 wait 常驻循环；函数当前只回读 claim、不写心跳，但删调用点会改 B 类逻辑。
- `sweep()`：仍有 8 处调用（`cmds.rs:2187/2606/2628`，`ops.rs:2745/2870/6634/9178`），空返回且无副作用，但删函数/调用点会触碰 B/C 类路径。
- 报告说明代替删除，符合简报「有调用点则保留签名不动」。

## 验证

命令：

```powershell
$env:PATH = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
$env:LIB  = "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
cargo +stable-x86_64-pc-windows-msvc test --offline
```

结果：`test result: ok. 251 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`（另有 0 测试的 bin target，同样 ok）。
编译仅有 3 条既有 dead_code 警告（`store::beat_claim` / `session_age` / `ui::auto_clear_on_sub`），与本次改动无关；`new_id` 警告已消失。

grep 结果：
- `new_id`：0 处。
- `src/events.rs` 中 `claim_id` 仅剩 3 处，均为刻意保留：兼容注释、serde alias、旧 jsonl 测试行。
- `e.claim_id` / `ev.claim_id` 在 `aggregator.rs` 与 `cmds.rs`：0 处。
- `arg_str(args, "claim_id")`：0 处。
- `write_wake_request` 签名中的 `claim_id`：0 处。

## 备注

简报给出的 dispatch 文件 `C:\Users\user\tba\data\dispatch\a4-claim-id-cleanup.json` 在运行时未找到；本报告按聊天简报要求落在 `D:\dev\mcp\a4-claim-id-cleanup.md`。