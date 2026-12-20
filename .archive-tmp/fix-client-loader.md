# 修复 client Loader 根因：实施报告

claim=clm-18ea4329195b4220-0
结论：已按只读诊断补齐 @local/dsh-tba-preset 的包根 host half、导出映射和顶层 Loader 行，并重建/部署 tba 0.2.79。未改 client.js 逻辑，未改 profile，未重启 DSH。

## 改动

1. 新增 `D:\dev\mcp\dsh-tba-preset\index.js`，内容仅 `export function apply() {}`，无副作用。
2. 更新 `D:\dev\mcp\dsh-tba-preset\package.json`：
   - version 1.1.9 -> 1.1.10；
   - exports 增加 `".": "./index.js"`，保留 `"./client": "./client.js"` 与 `"./*": "./*"`；
   - `dsh.client` 原样保留。
3. 更新 `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml`：末尾新增顶层 Loader 行，id `dsh-tba-preset-client`，name 为裸包名 `@local/dsh-tba-preset`；未改 preset-tba / preset-tbaptc 内容。
4. 更新 `D:\dev\mcp\src\preset_install.rs`：
   - 新增 `const TBA_INDEX = include_str!("../dsh-tba-preset/index.js")`；
   - 写 tba bundle 的清单从 6 个文件变为 7 个，加入 `("index.js", TBA_INDEX)`；
   - 单测文件清单、注释和期望消息同步改为 7 个文件。
5. bump `Cargo.toml` / `Cargo.lock`：tba-cli 0.2.78 -> 0.2.79。

## 验证

- `node --check dsh-tba-preset\index.js`：exit 0。
- `node --check dsh-tba-preset\client.js`：exit 0。
- JSON 解析 `dsh-tba-preset/package.json`：OK，version 1.1.10，根导出/子路径导出/`dsh.client` 均符合预期。
- MSVC `cargo +stable-x86_64-pc-windows-msvc test --offline`：234 passed; 0 failed; 0 ignored。
- MSVC `cargo +stable-x86_64-pc-windows-msvc build --release --offline`：成功；仅 1 条既有 warning（`src/ui.rs:172` field `paths` is never read）。
- `tba --version`：`tba 0.2.79`。
- 在 `D:\dev\mcp` 运行 `tba refresh`（不带 `-f`）：exit 0，输出 `已刷新 AGENTS.md: D:\dev\mcp\AGENTS.md（只刷自动块）`。
- `AGENTS.md` 标记核对：第 1 行 `<!-- tba:begin v0.2.79 -->`，第 52 行 `<!-- tba:end v0.2.79 -->`。

## 部署

- 停止前进程：
  - PID 63348，CommandLine 严格等于 `C:\Users\user\tba\tba.exe serve`；
  - PID 32936，CommandLine `"C:\Users\user\tba\tba.exe" sub`。
- 只停止了严格匹配 `C:\Users\user\tba\tba.exe serve` 的 PID 63348；sub PID 32936 未动。
- 停止后观察到 serve 由外部监督重新出现（PID 85976）；没有额外杀进程。复制 `tba.exe` 时被映像占用，按既有授权把旧 exe 改名为 `C:\Users\user\tba\tba.exe.old.20261123-024730`，再复制新 exe；`tbagui.exe` 直接覆盖成功。
- SHA-256（构建源 = 部署目标）：
  - `D:\dev\mcp\target\release\tba.exe` = `4AEEF0BB36127B290B02359E2997F02A5AF31A21AE4835C417CAD4AA737CBDD2`
  - `C:\Users\user\tba\tba.exe` = `4AEEF0BB36127B290B02359E2997F02A5AF31A21AE4835C417CAD4AA737CBDD2`
  - `D:\dev\mcp\target\release\tbagui.exe` = `38559224E3D2DA13D4217125BDDE84767D7E2A92AC33E3A1B17E2A966F95E88B`
  - `C:\Users\user\tba\tbagui.exe` = `38559224E3D2DA13D4217125BDDE84767D7E2A92AC33E3A1B17E2A966F95E88B`

## 仍需人工重启 DSH 后的验证

本次未重启 DSH，未调用 `tools.serve_start`，未运行 `tba done/close/ask`，未改 profile。请完全重启 DSH 后核对：

1. `window.__DSH_BOOT__.entries` 包含 id `@local/dsh-tba-preset`；
2. Plugins 行 `dsh-tba-preset-client` 为 active；
3. 顶部显示 `N 个后台任务 · M 个后台监听`（不再是默认“3 个后台任务”）。

REPORT=D:\dev\mcp\.archive-tmp\fix-client-loader.md; claim=clm-18ea4329195b4220-0; status=ok
