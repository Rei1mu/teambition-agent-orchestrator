# agent-5 报告：修复 /tba-serve 监听路由未注册

claim=clm-18ea6815b380742c-0
时间：2026-11-23 08:19–08:30 Asia/Shanghai
结论：代码修复完成；静态与本地回归全过；**live GET 仍 404，需完全退出并重启 DSH 后复验**。当前 DSH host 进程 8:04 启动，加载的是旧 bridge；子代理不重启 DSH，避免杀掉 lead/当前会话。

## 根因

preset scope 的 `ctx.get("webServer")` 在严格模式下拿到 `undefined`，`ctx.webServer` 又需要 `inject` 声明，导致 `tba-tool-serve.js` 里的 `webServer?.register?.()` 静默不注册；`GET /tba-serve/listeners` 返回 404，顶部 client 拿不到 serve rows，因而不显示「后台监听」。

## 改了什么

### 函数 / 入口清单

- `dsh-tba-bridge/index.js`
  - 新增 `serveRegistry()`：`Symbol.for('dsh-tba-bridge.serve-listeners.v1')` 共享 listener registry。
  - 新增 `publicServeJob()`、`stopServeListener()`：语义对齐 preset 的 `publicJob/requestStop`；不写 `ctx.jobs`，不触发 tool-jobs completion。
  - 新增 `resolveWebServer(ctx)`：优先 `ctx.root.webServer` / `ctx.root.get('webServer')`，再回退 `ctx.webServer` / `ctx.get('webServer')`，全程 try/catch。
  - 新增 `serveListHandler()` / `serveKillHandler()`；在 `apply()` 的 effect 里注册 `GET /tba-serve/listeners` 与 `POST /tba-serve/kill`，cleanup 里 dispose。
- `dsh-tba-preset/tba-tool-serve.js`
  - `listeners` 改为共享 registry；`apply()` 只保留 listener 生命周期 cleanup，删掉 preset scope 内的 webServer 路由注册和 HTTP handler。
  - `serve_start/serve_list/serve_output/serve_kill` 行为不变，仍不进 `ctx.jobs`。
- `src/caps.rs`
  - `BODY_DSH_PLUGIN` 新增「2.5 preset scope 取 host 服务要用 ctx.root」和 checklist；测试新增 `ctx.root.webServer` / 「严格模式」断言。
  - 本机 `dsh-plugin` 能力正文也用 `tba cap edit` 同步改掉旧的错误示例。
- `src/preset_install.rs`
  - 版本断言随 manifest 更新；`@local/dsh-tba-preset` 1.1.13 → 1.1.14，`dsh-tba-bridge` 0.1.1 → 0.1.2。
- 新增 `tests/serve-routes.test.mjs`：fake host webServer 验证两条路由注册，GET handler 返回 200 且读到 serve row，POST kill 返回 cancellation-requested。
- 活动安装副本已同步：`C:\Users\user\tba\presets\dsh-tba-bridge\index.js` 与 `package.json` 的 SHA-256 与源码一致。

没有改普通 job 计数，也没有把 serve listener 塞回 `ctx.jobs`。

## 验证结果

### node --check / Node 回归

```
SERVE_DECOUPLED_OK calls=2 sandbox=2
bridge dispatch tests passed
SERVE_ROUTES_OK
FINAL_CHECKS_OK
```

`node --check` 覆盖 `dsh-tba-bridge/index.js`、`dsh-tba-preset/tba-tool-serve.js`、活动安装副本 `C:\Users\user\tba\presets\dsh-tba-bridge\index.js`，全部通过。

### Rust

```
test ui::tests::ui_prefs_roundtrip_keeps_font_size ... ok
test ui::tests::wait_form_falls_back_on_bad_input ... ok

test result: ok. 236 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.07s
```

```
warning: `tba-cli` (bin "tba") generated 1 warning
    Finished `release` profile [optimized] target(s) in 18.75s
```

warning 是既有的 `PluginStatus.paths` dead_code，与本次改动无关。

### live GUI 复验（未完成）

```
GET http://127.0.0.1:57900/tba-serve/listeners
→ 404 (Not Found)
```

`serve_list` 仍有一条 running 的 `tba sub`（serve-mwsijtr7-1），说明 listener 本身在跑；404 只说明当前 host 还加载旧 bridge。顶部合并计数因此仍未验到。按 dsh-plugin 红线，必须完全退出 DSH、确认无残留进程、重启并新建会话后再验：

1. `GET /tba-serve/listeners` → 200 + 一条 kind=serve/label=tba sub 的 JSON。
2. 顶部「后台监听」显示合并计数 1，菜单能停监听。
3. `serve_start` / `serve_kill` 与 bridge wake 不回归。

## 任务收尾

已执行：

- `tba note clm-18ea6815b380742c-0 --text ...`
- `tba memory --project 6ae06170a7e3251f8323ead4 --append ... --section 踩坑`

未执行 done/close。