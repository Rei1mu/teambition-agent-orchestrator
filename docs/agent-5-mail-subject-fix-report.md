# agent-5 报告：修 tba 发邮件标题文案错误

claim: clm-18ea887b426af04c-0
用户原话：「"agent-2n由 tb start 新建" 这个邮件名也错了，应该是agent-2 哪来的由tb start 新建，而且不用tb用tba了」

## 根因
`apply_agent_tag_reuse` 复用合并时会把新需求追加进旧 note，格式是 `"agent-2\n由 tba start 新建"`。
但 `mail_source_tag` 原来只要 note 以 `agent-` 开头就把**整段 note** 返回，于是这整段被拼进：
- `mail_subject` 的主题前缀（显示为 agent-2n由 tb start 新建）
- `mail_from_name` 的发件显示名
- `mail_body` 的「来源」分区

\n 在界面上显示成 n，正是用户看到的 "agent-2n"。

## 改动清单（src/ops.rs）
| 函数/位置 | 改动 |
|---|---|
| `mail_source_tag` (原 3151) | 只取 note 首行，且必须严格匹配 `agent-<纯数字>`；后续备注不再进邮件，非 agent-N 备注返回空 |
| `start` (原 2358) | 新建 note 由 `"由 tb start 新建"` 改为 `"由 tba start 新建"` |
| `start` 错误分支 (原 2307) | 用法串 `tb start` 改为 `tba start` |
| 测试 `mail_subject_and_body_carry_agent_tag` (原 8470) | 新增合并 note 场景断言：主题只带 agent-2、不含「由 tba start 新建」/旧「由 tb start 新建」；发件名 == Some("agent-2")；正文来源只带 tag；非 agent-N 备注不当来源 |

未改动 `[TB <claim_id>]` marker（收信侧路由依赖，必须原样）。
其他 agent 提示词里残留的「tb」字样（如 ops.rs:5321 等）属于另一类文案，不在邮件标题路径，未动，避免扩大改动面。

## 验证
MSVC 环境：
```powershell
$env:PATH = "...\MSVC\14.44.35207\bin\HostX64\x64;$env:PATH"
$env:LIB  = "...\MSVC\14.44.35207\lib\x64;D:\d\winsdk_libs"
cargo +stable-x86_64-pc-windows-msvc build --release --offline
cargo +stable-x86_64-pc-windows-msvc test --offline
```

build 末 3 行：
```
    = note: `#[warn(dead_code)]` (part of `#[warn(unused)]`) on by default

warning: `tba-cli` (bin "tba") generated 1 warning
    Finished `release` profile [optimized] target(s) in 16.63s
BUILD_EXIT=0
```

test 末 5 行：
```
test result: ok. 237 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.08s

     Running unittests src\bin\tbagui.rs (target\debug\deps\tbagui-7348ff2168721391.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
TEST_EXIT=0
```

定向测试：`cargo test --offline mail_subject_and_body_carry_agent_tag` → 1 passed; 236 filtered out。

## 待 lead 决定
代码已改并编译通过，但**未部署** `target/release/tba.exe` 到 `C:\Users\user\tba\tba.exe`（多 agent 并行改同一工作区，避免互相覆盖）。用户要立刻见到修复需部署两个 exe。
