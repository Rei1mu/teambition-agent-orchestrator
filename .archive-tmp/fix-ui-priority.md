# 顶部任务/监听 UI 优先级修复报告

claim=clm-18ea4329195b4220-0

## 结论

已按只读诊断执行最小修复：自定义 client 注册参数新增 `priority: -1`，保留 `id: 'job-list'`、`order: 21`、`locale`、`inject` 和组件不变；未改分流逻辑，未重构。版本已按要求 bump，编译/Node stub/部署/refresh 均通过。

## 改动

1. `D:\dev\mcp\dsh-tba-preset\client.js:486-498`
   - 在 `ctx.slots.register({...})` 中新增 `priority: -1`（第 489 行）。
   - 保留：`name: 'conversation.session.header.actions'`、`id: 'job-list'`、`order: 21`、`locale: NS`、原 `inject`、`SplitJobListAction`。
   - 分流函数 `isListener` 与 `SplitJobListAction` 计数逻辑未改。
2. 版本：
   - `D:\dev\mcp\Cargo.toml:3`：`0.2.77` -> `0.2.78`。
   - `D:\dev\mcp\Cargo.lock:2806`：tba-cli `0.2.77` -> `0.2.78`。
   - `D:\dev\mcp\dsh-tba-preset\package.json:3`：`1.1.8` -> `1.1.9`。

## 验证

- `node --check dsh-tba-preset/client.js`：退出码 0，无语法错误。
- Node factory stub：临时脚本写在 `.archive-tmp\factory-priority-check.mjs`，验证后已删除。
  - 输出：`FACTORY_STUB_OK priority=-1 id=job-list order=21 locale=tbaJobSplit component=SplitJobListAction`
  - 断言覆盖：`options.priority === -1`、`id === 'job-list'`、`order === 21`、`locale === 'tbaJobSplit'`、`inject` 为函数、组件名为 `SplitJobListAction`、模块 `inject` 仍为 `jobs,slots,locale`。
- MSVC 离线 cargo：
  - `cargo +stable-x86_64-pc-windows-msvc test --offline`：退出码 0；日志 `.archive-tmp\cargo-test-v0.2.78.log`；`test result: ok. 234 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`；doctest `0 passed / 0 failed`。
  - `cargo +stable-x86_64-pc-windows-msvc build --release --offline`：退出码 0；日志 `.archive-tmp\cargo-build-v0.2.78.log`；`Finished `release` profile [optimized] target(s) in 15.14s`。仅有既有 warning：`field `paths` is never read`。

## 部署

- 停止前进程：
  - PID 76456，CommandLine 严格等于 `C:\Users\user\tba\tba.exe serve`：已精确匹配并停止。
  - PID 26528，CommandLine `"C:\Users\user\tba\tba.exe" sub`：未停止，保持运行。
- `tba.exe` 部署：
  - 直接覆盖失败：`The process cannot access the file 'C:\Users\user\tba\tba.exe' because it is being used by another process.`（sub 进程占用映像）。
  - 已按既有做法改名旧文件为 `C:\Users\user\tba\tba.exe.old.20261123023634`，再复制新 exe。
- `tbagui.exe` 部署：直接复制成功。
- 目标路径：
  - `C:\Users\user\tba\tba.exe`
  - `C:\Users\user\tba\tbagui.exe`
- SHA-256 核对（源 = 目标）：
  - `tba.exe`: `1AE1A152C18059939C0BD5C0949E241EE9A58A006985DAC91FB169AA4A41A046`
  - `tbagui.exe`: `7D4FFFB47C459DF9AFA764EA560C052352C104D8A14935D18164BD3BF2FF8E5F`
- 部署后进程：仅剩 PID 26528 的 `sub`；未重启 DSH。
- 未调用 `tools.serve_start`，未跑 `tba done/close/ask`。

## refresh

- 使用新 exe 执行 `tba refresh`（不带 `-f`），退出码 0。
- 日志：`.archive-tmp\tba-refresh-v0.2.78.log`，内容：`已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`。
- 回读 `D:\dev\mcp\AGENTS.md:1` 已为 `<!-- tba:begin v0.2.78 -->`。

## 未覆盖

- 未做 Web GUI 截图或 live slot inspect；按任务要求未重启 DSH。页面仍需刷新以加载新 client preset 并观察顶部徽标文案。

REPORT=D:\dev\mcp\.archive-tmp\fix-ui-priority.md; claim=clm-18ea4329195b4220-0; status=ok