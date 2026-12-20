# DSH 顶部任务/监听拆分 UX 第二轮修正报告

claim=clm-18ea4329195b4220-0

## 改动清单

1. `dsh-tba-preset/client.js`
   - 菜单改为 `createPortal(..., document.body)`（`const { createPortal } = require('react-dom')`），`position: fixed`；点击/ArrowDown 打开时用 `triggerRef.current.getBoundingClientRect()` 计算 `top/left`，右溢出或下溢出都回退到 8px。
   - `rootRef` 只包 trigger；新增 `menuRef` 指向 portal 节点，pointerdown 仅在 trigger 与菜单都不含 target 时关闭。Escape 关闭后回焦 trigger；打开时 queueMicrotask 聚焦菜单首个 button；trigger 补 ArrowDown；菜单 `role` 由 `dialog` 改为 `menu`。
   - 主题 token 全部换成已安装项：`--dsw-alias-label-primary/secondary/tertiary`、`--dsw-alias-border-l1/l2`、`--dsw-specific-menu`、`--dsw-alias-interactive-bg-hover`、`--dsw-alias-bg-layer-2`、`--dsw-alias-state-error-primary`、`--dsw-elevation-prominent`；原有 6 个不存在的 token 与暗色字面 fallback 已清除。
   - trigger 改双 span：`tba-job-split-full` 带完整文案/title/aria-label，`tba-job-split-compact` 显示 `N · M`。`ctx.effect` 注入一次 scoped `<style>`（`data-tba-job-split="compact"`），含 `@container (max-width: 460px)` 与 `@media (max-width: 900px)` 回退，effect cleanup 移除 style。
   - OutputPanel 读取 `observedView.gapBefore` 与 `observedView.error` 渲染 notice，继续保留 `output.empty`；新增 zh/en `output.gap` / `output.error` 文案。
   - 停止失败时 title/aria-label 改用新增 `kill.failed`（zh: 停止失败，点此重试；en: Stop failed, retry），armed/pending 逻辑未变。
   - 分流逻辑、`id: 'job-list'` 同 id 覆盖、`NS = 'tbaJobSplit'`、`inject: ['jobs','slots','locale']` 与 inject face 均未改。

2. 版本：
   - `Cargo.toml` / `Cargo.lock`：0.2.76 -> 0.2.77。
   - `dsh-tba-preset/package.json`：1.1.7 -> 1.1.8。
   - 未发现预设安装单测断言具体版本号，原有 `embedded_tba_serve_plugin_is_present`、`bundle_write_is_idempotent_and_errors_are_visible` 直接通过。

## 验证命令与输出摘要

- `node --check dsh-tba-preset/client.js` -> exit 0，无 stderr。
- Node factory stub 冒烟（`require` 仅命中 `react` / `react-dom`）-> id=`@local/dsh-tba-preset`；inject=[`jobs`,`slots`,`locale`]；slot=`conversation.session.header.actions job-list 21 tbaJobSplit`；inject face keys=`hooks,killJob,observe,watchRows`，killJob 返回 true；locale zh/en，含 `output.gap` / `output.error` / `kill.failed`。
- 同一冒烟强制展开 -> portal=`document.body`、role=`menu`、position=`fixed`、top=12/left=24；trigger 两 span 文案为完整 `1 个后台任务 · 1 个后台监听` 与紧凑 `1 · 1`，完整 span 带 title/aria-label；kill failed title/aria-label=`停止失败，点此重试`；输出 notice 两条：`……较早的输出已丢弃……`、`实时输出流中断：stream closed`，`pre` 文本=`hello`；style 注入 1 次，cleanup 后为 0。
- MSVC `cargo +stable-x86_64-pc-windows-msvc test --offline` -> exit 0，`test result: ok. 234 passed; 0 failed`（含两条预设安装单测）。
- MSVC `cargo +stable-x86_64-pc-windows-msvc build --release --offline` -> exit 0，`Finished release profile ... in 17.16s`；仅一条既有 warning：`src/ui.rs:172 field 'paths' is never read`。

## 部署与哈希

- 部署前检查：只有 `CommandLine` 为 `"C:\Users\user\tba\tba.exe" sub` 的 pid 47464；严格等于 `C:\Users\user\tba\tba.exe serve` 的进程为 0 个，未停止任何进程（包括 sub）。
- 因 sub 锁定旧映像，按既有授权把旧 `C:\Users\user\tba\tba.exe` 改名为 `C:\Users\user\tba\tba.exe.old.20261123022407`，再复制新 exe；`tbagui.exe` 目标路径单独核对，未写错。

SHA-256：

- `D:\dev\mcp\target\release\tba.exe`: `77FB2EDBE03309339D000F43A7E9D4663D7AF5AC9C11E048D4D21B1AC0AB3CCD`
- `C:\Users\user\tba\tba.exe`: `77FB2EDBE03309339D000F43A7E9D4663D7AF5AC9C11E048D4D21B1AC0AB3CCD`
- `D:\dev\mcp\target\release\tbagui.exe`: `44CF17BE2BB3E649923FA7BC5CD93B6FD85529C9234754922C12BFDB2EBF5CAB`
- `C:\Users\user\tba\tbagui.exe`: `44CF17BE2BB3E649923FA7BC5CD93B6FD85529C9234754922C12BFDB2EBF5CAB`

- `& 'C:\Users\user\tba\tba.exe' --version` -> `tba 0.2.77`（exit 0）。
- `& 'C:\Users\user\tba\tba.exe' refresh`（不带 -f）-> `已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`（exit 0）；AGENTS.md 第 1/52 行标记均为 `v0.2.77`。

## 边界与未做项

- 未调用 `tools.serve_start`，未重启 DSH，未跑 `tba done/close/ask`，未改 profile，未新增 bundle。
- 无浏览器现场控制；菜单裁剪/主题的实际视觉效果仍需 lead 重启 DSH 后刷新页面确认。

REPORT=D:\dev\mcp\.archive-tmp\fix-ui-split-v2.md; claim=clm-18ea4329195b4220-0; status=ok
