# DSH 后台监听避坑能力实施报告

- claim: clm-18ea4329195b4220-0
- 状态: ok

## 改动
- src/caps.rs：新增 BODY_DSH_LISTENER；BUILTIN 新增 dsh-listener（always=false）；dsh-plugin summary 扩到后台监听；SEED 6→7 并补 v7 注释。
- 正文按「何时用 / 红线 / 排查顺序 / 验证清单」组织，覆盖架构分层、serve_* 启停红线、sandboxPolicy、锁竞态、client 包根 entry、slot priority、renderer hooks、UI overlay、主题 token、bridge 精确静音、preset_install.rs 分发、验证清单；不写本机绝对路径，不把具体小版本当长期口径。
- 测试：首次加载含新能力；seeded=6 升级自动补 dsh-listener；用户改过的正文/on 开关不覆盖；正文关键词断言（__DSH_BOOT__、sandboxPolicy、priority:-1、createPortal、tba.exe sub、preset_install.rs）。
- Cargo.toml / Cargo.lock：tba-cli 0.2.68→0.2.81（仓库原工作副本为 0.2.80，按要求 bump 到 0.2.81）。

## 验证
- cargo +stable-x86_64-pc-windows-msvc test --offline --bin tba caps：18 passed，0 failed（仓库只有 bin target，无 lib target；--lib 报 no library targets found，因此改用 --bin tba）。
- cargo +stable-x86_64-pc-windows-msvc build --release --offline：成功，仅既有 src/ui.rs dead_code warning。
- 部署前 SHA-256：target/release/tba.exe DFCABB37E28D2BD5C3F96118CC06B837578B1BAD4A95C95AB363221D7B1C23AE；target/release/tbagui.exe A9BCE558405F46F8C7EF402BBEBF77F44CF737E3E6C0E7C6D36FCA93029D29C2。
- 严格只停止 CommandLine 精确等于 C:\Users\user\tba\tba.exe serve 的 PID 26492；tba.exe sub 未停止。旧 image 被占用，按 .old.<timestamp> 改名后复制；本次备份 tba.exe.old.20261123-031112 / tbagui.exe.old.20261123-031112。
- 部署后 SHA-256 与构建产物一致；安装版 tba --version=0.2.81。
- tba cap list：10 条，含 [开] dsh-listener；dsh-plugin summary 含「后台监听」。
- tba cap dsh-listener：正文正常读取，六个关键词全部 True；本机 caps.toml seeded 已升到 7。
- 未重启 DSH，未跑 tba done/close/ask，未改 profile。

## 备注
- 生成的 Rust 正文片段留在 .archive-tmp/cap-dsh-listener-body.rs.txt，仅供审计；报告完成后未作为交付物。
REPORT=D:\dev\mcp\.archive-tmp\cap-dsh-listener.md; claim=clm-18ea4329195b4220-0; status=ok
