# DSH 退出时清理本工作区 tba sub 监听

claim: clm-18ea683b19f61390-0

## 现象与定位

- 用户现象：右键托盘菜单退出 DSH 后，`tba.exe sub` 后台监听仍存活。
- DSH 托盘退出链（分析安装版 app.asar）：`DesktopTray.relabel()` 的 quit 菜单 → `app.quit()` → `app.on("before-quit")` → `finishQuit()` → `backend.close()` → `app.quit()`。
- 现有 serve 监听生命周期：`tba-tool-serve.js` 只在 `serve_kill`、插件 dispose 时 kill 进程；DSH 正常退出时这条链不保证跑到，且监听侧没有 host 消失检测。
- 约束：只能关掉“本工作区、本 DSH host 拉起”的监听，不能误杀别的 DSH 实例/工作区监听。

## 改动

### 1. 插件给监听打 host 标记

文件：`dsh-tba-preset/tba-tool-serve.js`
函数：`apply() → serve_start.execute()`

- `ctx.shell.resolve()` 注入 `env: { TBA_DSH_HOST_PID: String(process.pid) }`。
- 只有该 DSH host 通过 `serve_start` 拉起的 `tba sub` 才有这个环境变量；别的 DSH 实例/手工 CLI 启动的监听不受影响。
- DSH 的 shell executor 已确认按 `{ ...ENV_OVERRIDES, ...spec.env, ...spec.dshEnv }` 合并环境（app.asar PwshLocalExecutor / LocalBashExecutor），不会丢 PATH。

### 2. 监听自退

文件：`src/cmds.rs`
函数：`dsh_host_pid()`、`process_is_alive()`、`dsh_host_gone()`、`sleep_watching_dsh_host()`、`clear_own_pid_file()`、`subagent_watch()`

- 启动时读 `TBA_DSH_HOST_PID`；无标记时行为完全不变。
- 每轮 poll 前检查 host PID；等待轮询间隔时按 1 秒切片检查，host 退出后 ≤1 秒发现。
- Windows 用 `OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)` + `WaitForSingleObject(handle, 0)` 判断 host 是否退出；PID 不存在才判死，拒绝访问时宁可继续等，避免误判。
- 退出前只在 `.pid` 内容仍是自己 PID 时删除该文件；不向别的进程发 kill，不删别的 `.lock`/PID。
- 非 Windows 用 `/proc/<pid>` 存在性兜底（本项目实际交付 Windows）。

### 3. 单测

文件：`src/cmds.rs`
测试：`tests::dsh_host_liveness_detects_exited_process`

- 断言当前进程存活、短命子进程退出后被判定为不存活。

## 验证

```
node --check dsh-tba-preset/tba-tool-serve.js
=> node --check OK

cargo +stable-x86_64-pc-windows-msvc test --offline dsh_host_liveness_detects_exited_process
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.02s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

cargo +stable-x86_64-pc-windows-msvc build --release --offline
warning: `tba-cli` (bin "tba") generated 1 warning
    Finished `release` profile [optimized] target(s) in 17.05s

部署：C:\Users\user\tba\tba.exe（旧 exe 改名 tba.exe.old.20261123-083235 后复制）
SHA256 src=dst=BFAADA400504073D7DA3DE36BBC5B2324CDBCD82704E24F7E8F0184267587DE3 match=True
tba --version => tba 0.2.84
```

release build 的 warning 是已有 `src/ui.rs:181 PluginStatus.paths` dead_code，与本次改动无关。

## 部署后动作 / 限制

- 已部署新 `tba.exe`，`dsh-tba-preset/tba-tool-serve.js` 在 profile 的 linked bundle 源码里已改；**需要完全退出并重启 DSH**，新会话再跑 `serve_start()` 才会带 host PID 标记。
- 当前已经存活的旧监听是改动前启动的，没有 `TBA_DSH_HOST_PID`，不会因本次部署自动退出；重启后新 `serve_start` 会按现有锁逻辑接管/替换它。
- 本次未改 `dsh-tba-bridge/index.js` 的 `/tba-serve/listeners` 路由（agent-5 的范围），也未改 UI。

## 改动函数清单

- `dsh-tba-preset/tba-tool-serve.js`: `apply()`, `serve_start.execute()`
- `src/cmds.rs`: `dsh_host_pid()`, `process_is_alive()`, `dsh_host_gone()`, `sleep_watching_dsh_host()`, `clear_own_pid_file()`, `subagent_watch()`, `tests::dsh_host_liveness_detects_exited_process`
