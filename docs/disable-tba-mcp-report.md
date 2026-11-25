# 关闭 tba MCP server 报告（agent-4 / clm-18ea7d3000498e2c-0）

## 结论

两处已一起关闭：DSH profile 里 `mcp-tba` 加 `disabled: true`；tba 源码的 `serve` 子命令默认直接报错，不再启动 stdio MCP server。`mcp_server.rs` 整块保留，CLI 子命令仍注册、参数未变；只有显式设置 `TBA_ENABLE_MCP=1` 才放行，便于临时排查和回滚。crate 版本 0.2.83 → 0.2.84，用于触发 AGENTS.md 版本门刷新。未部署 exe，未触碰其他 agent/MCP 条目。

## 改动

1. `C:\Users\user\.dsh\profiles\desktop\cordis.patch.yml`
   - `- insert:` 下的 `- id: mcp-tba` 增加 `disabled: true`，位置在 `name` 与 `config` 之间，与 `mcp-mortis` / `mcp-comfy` 写法一致。
   - 该条目的 `name / transport / serverName / command / args` 原样保留；其他条目一个字没动。

2. `src/cmds.rs`（`mcp_server.rs` 未改）
   - `Cmd::Serve` 仍由 clap 注册（`src/main.rs` 的 enum 未动），dispatch 分支先检查 `TBA_ENABLE_MCP`：
     - 未设置或不是精确值 `"1"`：`return Err(MCP_DISABLED_MESSAGE.to_string())`，报错原文：`MCP 已禁用，请从 profile 移除 mcp-tba；如确需临时启用，设置 TBA_ENABLE_MCP=1`。
     - 设置 `TBA_ENABLE_MCP=1` 才调用 `crate::mcp_server::serve(&store)`。
   - 新增纯函数 `mcp_serve_enabled(flag: Option<&str>)` 和常量 `MCP_DISABLED_MESSAGE`；不引入新 CLI 参数、不改 config schema、不影响 `tba mcp` 配置打印 / `tba tools` / `tba sub` 等其他命令。

3. 版本：`Cargo.toml` 与 `Cargo.lock` 的 `tba-cli` 版本均改为 `0.2.84`。AGENTS.md 自动块未手改；新 exe 跑 `tba refresh`（或任意触发 ensure 的命令）时版本门会从 v0.2.83 刷到 v0.2.84。

4. 单测：`src/cmds.rs` 测试模块新增 `mcp_serve_is_disabled_by_default`，断言 `None / "true" / "0"` 都不放行，只有 `"1"` 放行，并校验报错文案包含「MCP 已禁用，请从 profile 移除 mcp-tba」。

## 验证（本机实测）

1. YAML 语法：`python -c "import yaml... yaml.safe_load(...)"` → `yaml_ok entries=18 mcp-tba=[{... 'disabled': True, 'config': {'serverName': 'tba', ...}}]`；顶层仍是 18 个 patch 条目，只有 mcp-tba 命中且 disabled 为 True。
2. MSVC 全量离线单测：`D:\dev\mcp` 下按 AGENTS.md 设置 PATH/LIB 后跑 `cargo +stable-x86_64-pc-windows-msvc test --offline --quiet`
   - `test result: ok. 236 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.06s`（bin 测试）
   - 第二个 target `0 passed; 0 failed`；退出码 0。
3. debug CLI 实测（未部署）：`cargo +stable-x86_64-pc-windows-msvc build --offline --quiet` 后运行 `target\debug\tba.exe`
   - `--version` → `tba 0.2.84`
   - `--help` → `help_serve=present`（子命令没被删）
   - `serve` → `serve_exit=1`，`错误: MCP 已禁用，请从 profile 移除 mcp-tba；如确需临时启用，设置 TBA_ENABLE_MCP=1`
4. 静态复核：grep 0.2.83 仅剩 AGENTS.md 自动块（等新 exe refresh）；源码 `mcp_server.rs` 完整保留，`Cmd::Serve` / GitButler exempt 分支未改动。

## 部署后要做（主代理执行）

1. 先关掉运行中的 `tba` 进程，再用 release 产物替换 `C:\Users\user\tba\tba.exe`（若 tbagui 也有改动则一并替换）；本子代理没有部署，也没有生成 release exe。
2. 在需要刷新的工作区跑新 exe 的 `tba refresh`，确认 AGENTS.md 自动块 `<!-- tba:begin v0.2.84 -->` / `<!-- tba:end v0.2.84 -->`。老 AGENTS.md 遇新 exe 也会自动失效重写。
3. 重载 DSH profile 或重启 DSH，使 `disabled: true` 生效；确认插件列表里 `mcp-tba` 为禁用，会话里不再出现 `mcp__tba__*` 工具，且没有 `tba.exe serve` 常驻进程。
4. 若确实要临时恢复 MCP：从 profile 移除 `mcp-tba` 的 `disabled: true`，并在 MCP client 启动 `tba.exe serve` 时把 `TBA_ENABLE_MCP=1` 传进子进程环境；用完恢复禁用。不要跑 `tba mcp --install` 去别的客户端重新挂载。

## 产物

- 改动文件：`C:\Users\user\.dsh\profiles\desktop\cordis.patch.yml`、`Cargo.toml`、`Cargo.lock`、`src/cmds.rs`
- 本报告：`docs/disable-tba-mcp-report.md`
- 未部署 exe；未执行 tba note/ask（由主代理收尾）。
