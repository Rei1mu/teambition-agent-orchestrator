# DSH bridge clear 能力实现报告（agent-1）

## 任务与结论

已实现 `POST /tba-bridge/clear`：校验 loopback + `x-tba-bridge-token`，按 `sessionId` 找到 live lead agent，临时替换 compaction 的 `summarize` 为固定模板摘要后调用 `compactNow(agent, signal)`，返回 `{ok:true, shadowed:n}` 或 `{ok:false,error}`。没有调用 LLM 摘要，没有删除 session log，没有改动子代理会话或 catalog，没有修改任何 Rust 文件。

## 实际加载路径确认

- 运行中的 DSH 进程：`D:\dsh\DeepSeek Harness.exe`，命令行传入 profile 目录 `C:\Users\user\.dsh\profiles\desktop`。
- `C:\Users\user\.dsh\profiles\desktop\package.json` 第 18 行：`"dsh-tba-bridge": "link:C:/Users/user/tba/presets/dsh-tba-bridge"`；第 26 行 bundles 含 `dsh-tba-bridge`。
- 因此实际加载副本是 `C:\Users\user\tba\presets\dsh-tba-bridge\index.js`。
- 同步更新了源码 `D:\dev\mcp\dsh-tba-bridge\index.js` 和安装副本；两文件 SHA256 相同。

## 改动内容

文件：`D:\dev\mcp\dsh-tba-bridge\index.js` 与 `C:\Users\user\tba\presets\dsh-tba-bridge\index.js`

1. 新增常量：
   - `CLEAR_PATH = '/tba-bridge/clear'`
   - `CLEAR_SUMMARY_TEXT = '[tba-clear] 历史已按固定模板截断；本次未调用 LLM 摘要。'`
2. 新增模块级 Promise 链互斥 `clearMutex` / `withClearMutex(task)`，把整个 clear 操作串行化，避免临时替换共享 `compaction.summarize` 时并发串扰。
3. 新增 `clearOne(sessionId)`：
   - 用 `agents.list()` 查找 `a.id === sessionId || a.session?.id === sessionId`，且 `a.session?.header?.origin !== 'subagent'`；找不到返回 404 `{ok:false,error:'live lead agent not found'}`。
   - 取 `ctx.get('compaction')`；服务或 `summarize` hook 不可用时返回 503。
   - 保存原 `summarize` 及其 own-property 状态，临时替换为返回固定内容的对象：
     `{summary:[{type:'text',text:CLEAR_SUMMARY_TEXT}],provider:'tba-clear',model:'template'}`。
   - 调用 `compaction.compactNow(agent, new AbortController().signal)`，成功返回 `{ok:true,shadowed:result?.shadowedSeqs?.length ?? 0}`；异常返回 `{ok:false,error}`。
   - `finally` 恢复原方法（原本是继承的就 `delete` 临时 own property），写 `clear-done` 诊断。
4. 新增 `clearHandler`：
   - loopback 检查：403；非 POST：405 + JSON；Content-Type 非 JSON：415；token 不匹配：401；body 超限：413；JSON/对象/sessionId 非法：400。
   - 合法请求交给 `clearOne`，统一 `sendJson`。
5. 在 `ctx.effect` 中同时注册 `/tba-bridge/wake` 和 `/tba-bridge/clear`，dispose 时一起清理；effect 标签改为 `dsh-tba-bridge: HTTP wake/clear routes`。

## 验证

1. `node --check` 通过：
   - `node --check D:\dev\mcp\dsh-tba-bridge\index.js`
   - `node --check C:\Users\user\tba\presets\dsh-tba-bridge\index.js`
   - 两个命令 exit code 均为 0。
2. 两副本同步：
   - SHA256 均为 `7D11AE26F90F163798DDF96DEAF08E786E12C14CAE8D8E19901630AED02D994D`。
3. 用 fake ctx / fake compaction 做了行为测试（临时脚本已删除），输出 `CLEAR_ROUTE_TEST_OK`，覆盖：
   - 路由已注册；
   - 有效 lead 返回 200 + `{ok:true,shadowed:4}`；
   - `compactNow` 收到的 `summarize` 返回固定文本、`provider:'tba-clear'`、`model:'template'`；
   - `finally` 后 `summarize` 恢复为原型方法，不再有临时 own property；
   - 子代理 sessionId 返回 404，且不触发 compact；
   - 错 token 401、非 loopback 403、空 sessionId 400；
   - 两个并发 clear 请求串行执行，fake compaction 的最大并发数为 1。

## 备注

- 当前 DSH 进程仍在运行旧的已加载插件代码；新 JS 文件要等 DSH 重启/插件重新加载后才会注册 `/tba-bridge/clear`。本次没有重启 DSH，避免打断当前会话。
- 工作树在接手前已有多处未提交改动（含 `dsh-tba-bridge/index.js` 的既有改动）；本子代理只加了上述 clear 相关内容，未触碰 Rust 文件。
