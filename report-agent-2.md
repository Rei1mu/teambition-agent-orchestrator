# agent-2 报告：tba 生成的 AGENTS.md 文案按 Untitled-1.txt 改

claim: clm-18ea86ecfa471f00-0
用户原话：tba自己生成的agents.md文案 按照D:\dev\mcp\Untitled-1.txt 这个改

## 改了什么

全部改动只在 `D:\dev\mcp\src\ops.rs`：

1. `ENTRY_BODY` 常量（新增，L5927–L5941）：raw string 逐字取 `Untitled-1.txt` 的 17 行正文
   （tba sub 入口 = `serve_start()`；lead / 子代理 / tba ask / 交回与回复 / 收到用户回复自己判断分派 /
   Lead 瘦身 / 通用能力 / 默认回复风格，一段不少）。命令一律写作 `tba`，不用 `{exe}` 占位。
2. `ULTRACAVE_BODY` 常量（L5922）：风格标题后去掉一个空行，使生成块与文件逐字一致。
3. `ensure_entry_at`（L5943）：
   - 签名 `cmd: &str` → `_cmd: &str`，删掉不再使用的 `let exe = cmd.to_string();`
   - `let entry = ENTRY_BODY;`（L5953），替换原 format! 模板
   - begin/end 内拼装时入口块后只推一个 `"\n"`（L6003），原来是 `"\n\n"`
   - 保留 begin/end 标记与版本指纹（结构不变，refresh 版本门照常工作）
4. 同步更新 9 处入口文案断言（L7600 / L7606 / L7653 / L7690 / L7771 / L7859 / L8191 / L8213 / L8284），
   把旧措辞（## 任务队列入口、lead单独一个task、lead: 回 1、主代理不自己写…）换成目标文案。
   模拟老文件的 fixture 字符串未动。

改动函数/位置清单：`ENTRY_BODY`(新增) · `ULTRACAVE_BODY` · `ensure_entry_at` ·
ops.rs 测试 `entry_file_has_lead_single_task_rule` / `refresh_force_drops_user_content` /
`generated_text_wrapped_by_begin_end_and_user_text_after_end` / `old_bootstrap_version…` /
`entry_file_adds_rules_without_touching_user_content` / `entry_file_refreshes_when_lead_delegation_rule_missing` /
`entry_migrates_three_legacy_blocks_into_one` 的断言。

## 怎么验（MSVC 环境）

`cargo +stable-x86_64-pc-windows-msvc build --release --offline`：exit 0，最后 3 行：
```
    = note: `#[warn(dead_code)]` (part of `#[warn(unused)]`) on by default
warning: `tba-cli` (bin "tba") generated 1 warning
    Finished `release` profile [optimized] target(s) in 16.05s
```
（唯一 warning 是既有的 PluginStatus.paths dead_code，与本次改动无关。）

`cargo +stable-x86_64-pc-windows-msvc test --offline`：exit 0，最后结果行：
```
test result: ok. 237 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.07s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

端到端：用新编译的 `target\release\tba.exe` 在临时目录跑 `refresh`，取 begin/end 之间正文与
`D:\dev\mcp\Untitled-1.txt` 逐字比对 —— **完全一致（true）**；begin/end 标记各 1 次。临时目录已删除。

## 剩余 / 疑问

- 未部署 `tba.exe`，也未刷新工作区现有的 `D:\dev\mcp\AGENTS.md`：本次只改代码，按代码任务边界收手。
  要生效需部署后对目标工作区跑 `tba refresh`。
- 未做提交推送、未 done/close、未问用户（需求明确）。
