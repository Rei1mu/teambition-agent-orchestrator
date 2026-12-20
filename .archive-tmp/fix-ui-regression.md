# UI 回归修复报告

- claim: clm-18ea4329195b4220-0
- 目标: 修复后台任务展开菜单透明、trigger icon 与行内状态点/运行时长丢失。
- 修改范围: 仅 `dsh-tba-preset/client.js`、`Cargo.toml`、`Cargo.lock`、`dsh-tba-preset/package.json`；`AGENTS.md` 由 `tba refresh` 自动刷新。

## 代码改动

1. 菜单底色由半透明 `var(--dsw-specific-menu)` 改为实色 `var(--dsw-alias-bg-layer-2)`；边框、文字色、`boxShadow: var(--dsw-elevation-prominent)` 保持要求值。
2. trigger 文案前加入内联 SVG 双层列表图标，颜色 `var(--dsw-alias-label-tertiary)`；未引用 `@deepseek-ai/dsh-client-ui-primitives`。
3. 每行内容最左、label 前加入 8px 状态点：running=business-primary，stopping/killed=warn-primary，completed=done-primary，failed=error-primary，`flex: 0 0 auto`。
4. 恢复运行时长：新增 `now` state，菜单打开且有 live row 时立即采样并每秒更新；elapsed 按 live/终止时间计算；格式分秒/分秒/时分。duration span 使用 label-tertiary，并带 title 与 aria-label。
5. 在 `tbaJobSplit` 的 zh/en 字典加入 `duration.s`、`duration.ms`、`duration.hm`，以及标题用的 `duration.title.live`、`duration.title.done`。
6. 版本: tba-cli 0.2.79 -> 0.2.80；dsh-tba-preset 1.1.10 -> 1.1.11。

## 验证

- `node --check D:\dev\mcp\dsh-tba-preset\client.js`: pass。
- Node factory stub: `FACTORY_STUB_OK menu-bg=var(--dsw-alias-bg-layer-2) dots=3 durations=3 svg=1`。
  - 断言菜单 background/border/color/boxShadow；
  - 断言 trigger SVG 与 12px tertiary 图标样式；
  - 断言状态点 token 与 8px/flex 样式；
  - 断言 duration 文本、title/aria-label 与 tertiary 颜色；
  - 断言 zh/en 的全部 duration locale keys。
- MSVC offline: `cargo +stable-x86_64-pc-windows-msvc test --offline` -> 234 passed, 0 failed。
- MSVC offline: `cargo +stable-x86_64-pc-windows-msvc build --release --offline` -> finished release profile；仅有既有 `field paths is never read` warning。
- 构建产物 `tba.exe --version` -> `tba 0.2.80`。

## 部署

- 只停止 CommandLine 严格等于 `C:\Users\user\tba\tba.exe serve` 的进程：PID 91472。
- `C:\Users\user\tba\tba.exe sub`（PID 64708）未停止；占用映像时按约定把旧 exe 改名为 `C:\Users\user\tba\tba.exe.old.20261123030034` 后复制新 exe。
- 目标与源哈希一致：
  - `tba.exe` SHA256 `0FAE9DF034123F7FC4B2B57D14E2E39E0A21936E63E55295E26404EE0D4F14E4`
  - `tbagui.exe` SHA256 `E1DA27CB1CAB5FD6CD3372AE5AE3FF3EA740CA56F004882A4D242E4268480388`
- 用新 exe 执行 `C:\Users\user\tba\tba.exe refresh`（不带 `-f`）成功，输出 `已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`。
- `AGENTS.md` 首行确认为 `<!-- tba:begin v0.2.80 -->`。
- 未调用 `tools.serve_start`，未重启 DSH，未执行 `tba done/close/ask`，未改 profile。

REPORT=D:\dev\mcp\.archive-tmp\fix-ui-regression.md; claim=clm-18ea4329195b4220-0; status=ok