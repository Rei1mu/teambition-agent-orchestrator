# a1：清空 serve 启动输出

## 任务
serve 是复制 job 写的插件；把 `started serve-xxx (tba sub listener)` 这条输出改为空，试试。

## 改了什么
- 文件：`D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js` L99
- `serve_start` 的 `output.render`：`text: `started ${value.jobId} (tba sub listener)`` → `text: ""`。
- 其余不动：render 仍返回单个 text block；schema、presentationMeta、execute 及其他工具均未改。
- 安装位置 `C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset` 是指向该源码的 Junction，源码改完安装副本同步，无需复制。

## 改动函数清单
- `apply()` → `ctx.tools.register(defineTool({ name: "serve_start" }))` 的 `output.render`（唯一改动点）
- 未改：`serveRegistry()` / `nextId()` / `isLive()` / `processOutcome()` / `settle()` / `presentJobCall()` / `serve_start.execute` / `presentationMeta`

## 编译/测试结果（末 5 行）
- `node --check D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js` → NODE_CHECK_OK
- grep L99 现为 `text: ""`；原输出串在该文件已无残留
- 源码/安装副本 SHA-256 一致：8B397C5082FBECAD0A98C484E1E419629E64D98414FC289CE76ACF37800392C6
- 全项目 *.js/*.ts/*.rs 扫描无其他存活源码副本含该输出串（docs/report/jsonl 属历史记录，未动）
- 未跑 Rust 编译/单测：本次纯 JS preset 文案改动，不涉及 Rust 代码

## 生效说明
- preset 插件改动需完全退出并重启 DSH、新建会话才生效；本次未重启（当前会话运行在 DSH 内，重启会中断任务）。