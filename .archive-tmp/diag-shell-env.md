# serve_start 下 tba sub 秒退：shell env / sandbox 排查

## 结论

不是 TBA_DATA_DIR / cwd / PATH / ACL 权限问题，而是 sandbox policy 注入差异。

- tools.ps（pwsh-lite）把会话级 sandboxPolicy 传给 ctx.shell.resolve，当前会话为 danger-full-access，因此全权限启动，tba sub 能挂锁常驻。
- serve_start 只传 command/workdir/onExpiry，没有传 sandboxPolicy，也没有传 dshEnv。沙箱执行器回退到部署级默认 workspace-write，在 Windows 上经 ACL restricted-token runner 启动；该 token 只被授予 DSH workspace 根和私有 temp 的写权限，C:\Users\user\tba\data\sub\*.lock 在授权范围外，于是 OpenOptions::new().create(true).write(true) 打开锁文件返回 os error 5（拒绝访问）。这与“当前用户 FullControl / FileShare.None 探测可打开 / 直接启动能挂上”不矛盾：拒绝来自受限 token，不是普通用户 ACL。
- 未发现 serve_start 使用不同 data root 的证据。tba CLI 根本不解析 TBA_DATA_DIR；TBA_DATA_DIR 只被 bridge 使用。

## 证据

### 1. 实际组合与默认策略

- DSH CLI 0.2.2-rc.5；DSH_INSTALL_DIR=D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh，DSH_NODE_EXECUTABLE=D:\dsh\DeepSeek Harness.exe，DSH_PROFILE_DIR=C:\Users\user\.dsh\profiles\desktop。
- D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-base\cordis.patch.yml:234-257：Windows 挂载 dsh-subprocess-local、dsh-sandbox-local、dsh-sandbox-policy、dsh-pwsh-sandbox；禁用 dsh-bash-sandbox，启用 dsh-pwsh-sandbox。
- 同文件 :243-247：sandbox-policy 默认 mode = process.env.DSH_PERMISSION_MODE ?? "workspace-write"，workspaceRoot = process.cwd()。实测 DSH_PERMISSION_MODE 为空，故部署默认是 workspace-write。
- C:\Users\user\.dsh\profiles\desktop\cordis.patch.yml:40-53：permission.defaultPreset = danger-full-access。
- dsh-permission-presets/src/index.ts:429-443：新 session 会用 defaultPreset 写 sandbox/mode 事件，所以当前会话是 danger-full-access。这也解释了 tools.ps 返回的 sandbox.mode=danger-full-access。

### 2. pwsh-lite 与 serve_start 的关键差异

- D:\dev\mcp\dsh-pwsh-lite\index.js:384-397：
  - resolveSandboxPolicy(exec) = sandboxPolicy.resolve({ session: exec.agent.session })
  - request 同时带 dshEnv: ctx.shellEnv.collect(exec) 和 sandboxPolicy: policy
- D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js:166-181：
  - 只做 ctx.workingDirectory.ensure(...)
  - ctx.shell.resolve({ command: COMMAND, workdir: cwd, onExpiry: "none" })
  - 没有 dshEnv / env / sandboxPolicy；onExpiry:"none" 只关闭 deadline，不改变 sandbox。
- dsh-shell/src/types.ts:86-103,127-136：env、dshEnv、sandboxPolicy 都是 ShellExecRequest 的可选字段；dshEnv 最后合并。
- dsh-pwsh-local/src/index.ts:163-184：resolve 原样携带 request 的 env/dshEnv/sandboxPolicy。
- dsh-subprocess/src/index.ts:73-87：scrubbedParentEnv() 移除 credential-shaped 名称和所有 DSH_*，保留 PATH/HOME/locale/proxy；TBA_* 不会被 DSH 注入。
- dsh-shell-env/src/index.ts:164-200：ctx.shellEnv.collect() 注入 DSH_HOME/DSH_SHELL/DSH_SESSION_ID/DSH_PROFILE/DSH_PROFILE_DIR/DSH_INSTALL_DIR/DSH_NODE_EXECUTABLE。serve_start 没传，所以这些也没有；但它们与 tba 锁路径无关。
- dsh-pwsh-local/src/index.ts:198-217：子进程 env = ENV_OVERRIDES + spec.env + spec.dshEnv；cwd = spec.workdir。两边 cwd 都来自 ctx.workingDirectory.ensure，相同。

### 3. 为什么缺 sandboxPolicy 会变成 workspace-write

- dsh-pwsh-sandbox/src/index.ts:92-94：resolve(request) 使用 request.sandboxPolicy ?? this.ctx.sandboxPolicy.resolve()
- dsh-sandbox-policy/src/index.ts:208-219：resolve({})（无 session）取 defaultMode 和 fallback workspaceRoot，不带 sessionId。
- 因此 serve_start 从会话的 danger-full-access 掉到部署默认 workspace-write，并且是 agentless 分支。
- dsh-sandbox-local/src/index.ts:389-397：agentless / read-only 分支把 --workspace 设为 policy.workspaceRoot、--temp 设为 tmpdir()，无 --write-sid/--temp-write-sid。
- dsh-sandbox-windows-acl/src/runner.ts:149-169：standalone workspace-write 只把 parsed.workspace 作为 writableDirs，另建私有 temp；其他可写路径被拒绝。
- dsh-sandbox-windows-acl/src/index.ts:4-12,26-28,284-304：机制是 WRITE_RESTRICTED token（假定 workspace/temp capability SID），写访问交集限制；读、网络、进程可见性不受限。
- dsh-sandbox-local/src/index.ts:8-20,389-407 与 dsh-sandbox-windows-acl/src/index.ts:26-28：Windows ACL rung 是 partial enforcement，workspace 和 temp 之外的写会被拒。

### 4. 与 tba sub 错误的对应

- src/cmds.rs:394-427：acquire_sub_lock 重试 3 次；失败信息原文来自 :461-464。
- src/cmds.rs:443-451：锁目录 store.root.join("sub")，锁文件 {key}.lock，PID 文件 {key}.pid。
- src/store.rs:578-587：try_lock_path 用 OpenOptions::new().create(true).write(true).truncate(false).open(path)；受限 token 在这里得到“打开tba sub 监听失败: 拒绝访问。 (os error 5)”。
- 错误文本与用户提供完全一致，且发生在进程已启动之后，所以“能启动 pwsh/tba.exe，但抢锁失败”符合该路径。

### 5. data root 检查

- src/config.rs:154-175：data_dir() 只会：
  1. current_exe().parent().join("data")（若存在）
  2. 否则 USERPROFILE/tba/data（若它是目录）
  3. 否则仍返回 exe 同级 data
  4. current_exe 完全失败时返回相对 data
- src/store.rs:132-136：Store::new 的 root = crate::config::data_dir()。
- src/config.rs:365-383：config.toml 路径 = root/config.toml。
- 全仓 grep：TBA_DATA_DIR 仅出现在 dsh-tba-bridge/index.js:22、bridge README、tests 和文档中；src/config.rs / src/store.rs 没有任何 TBA_DATA_DIR 解析。CLI 不读这个变量。
- 实测环境：TBA_DATA_DIR=空，TBA_AGENT=空，TBA_OFFLINE=空，USERPROFILE=C:\Users\user。直接启动与 serve_start 的 cwd 相同（都来自 workingDirectory.ensure），PATH 也来自同一个 scrubbedParentEnv。
- 未发现 serve_start 把数据写到 profile / DSH install 下或其他 data root 的证据；已知成功路径仍是 C:\Users\user\tba\data。

### 6. 有界搜索（ASAR 感知）

用 ELECTRON_RUN_AS_NODE=1 + D:\dsh\DeepSeek Harness.exe 的 node 脚本，递归扫描 D:\dsh\resources\app.asar\dsh\node_modules：
- 17930 个文件被读取（js/mjs/cjs/ts/cts/mts/json/md/yml/yaml，排除 .map），8 个 >1MiB 跳过，0 错误。
- 命中数：TBA_DATA_DIR 0、DSH_SESSION_ID 27、onExpiry 47、sandbox_permissions 129、shell.execute 16、spawn 1593。
- 额外单独扫描 profile：TBA_DATA_DIR 也只在 bridge（非 DSH node_modules）和测试中出现。
- pwsh-lite 本地插件位于 D:\dev\mcp\dsh-pwsh-lite\index.js，由 profile package.json:9,36 和 tba preset cordis.patch.yml:51-52,157-158 挂载。

## 最小修复建议（未改文件）

1. 首选，保留 shell service 封装：在 tba-tool-serve.js 注入 sandboxPolicy，并把会话 policy 传给 resolve，与 pwsh-lite 对齐：
   - inject 增加 "sandboxPolicy"
   - ctx.shell.resolve({ command: COMMAND, workdir: cwd, onExpiry: "none", sandboxPolicy: ctx.sandboxPolicy.resolve({ session: exec.agent?.session }) })
   - 当前 defaultPreset=danger-full-access 的会话会以全权限启动 listener，锁文件可打开。
   - 风险：listener 的 sandbox 在 spawn 时固化；若之后把会话切到 read-only/workspace-write，旧的 listener 不会被改策略，重挂时可能再次失败。
2. 不推荐但最直接：在 serve_start 内强制 sandboxPolicy: { ...ctx.sandboxPolicy.resolve(), mode: "danger-full-access" }，或全局设 DSH_PERMISSION_MODE=danger-full-access。
   - 风险：绕过用户当前选择的文件策略；全局设置影响所有 shell 调用，范围过大。
3. 不要指望这两项：
   - env: { TBA_DATA_DIR: "C:\Users\user\tba\data" }：CLI 不读该变量，不会改变锁路径。
   - 仅把 COMMAND 改成绝对路径 C:\Users\user\tba\tba.exe sub：PATH 解析不是失败点；拒绝发生在打开锁文件，绝对路径无效。
   - 绕开 ctx.shell 直接 ctx.subprocess.spawn：可行但等于放弃 shell service 封装，需自行处理 env scrub / 生命周期，不符合“保留 shell service 封装”的决定。

REPORT=D:\dev\mcp\.archive-tmp\diag-shell-env.md; claim=none; status=ok