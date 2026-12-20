# DSH Web 顶部任务/监听拆分调研

范围：桌面安装 D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh，CLI 版本 0.2.2-rc.5（D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh\package.json:4）。本次只读；未改安装源码、未改 profile。当前会话没有 cordis_inspect_query，所以运行时槽位/服务只按已安装源码与文档判定，未做浏览器现场核验。

## 1. 前端源码定位（ASAR 感知读取）

直接 glob/grep 不能进 app.asar；用 ELECTRON_RUN_AS_NODE=1 + D:\dsh\DeepSeek Harness.exe 起 ASAR 感知 Node 列出/搜索，再用 Host read 读取。包根：D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-client-ui-jobs（版本 0.2.2-rc.5）。

| 文件 | 关键行 | 作用 |
|---|---|---|
| src\client\JobListAction.tsx | 332–365 | 顶部 action 入口：读 state.rows[sessionId]，拆 liveRows/settledRows，算 visibleCount |
| 同上 | 500–503 | 顶部文案唯一生成点：count = liveRows.length > 0 ? liveRows.length : visibleCount；t(count === 1 ? 'count.idle.one' : 'count.idle.other', { count }) |
| 同上 | 545–565 | 每行 JobItem，传 job / 输出 view / kill |
| 同上 | 567–633 | 一个 trigger + 一个 portal 菜单：countLabel 同时用于 tooltip、aria-label、可见 span[data-job-count]；菜单内只有“进行中/已结束”两段 |
| 同上 | 179–241 | 行内已显示 job.kind 和 job.label；监听行现在是 kind=serve、label=tba sub |
| src\client\locales.ts | 4, 7–13, 48–54 | 命名空间 job；中文 key count.idle.one/other = “{count} 个后台任务”，list.aria = 后台任务；英文对应 {count} background job(s) |
| src\client\index.ts | 27, 33–52 | inject = ['jobs','slots','locale']；注册 job 字典；向 conversation.session.header.actions 注册 id: 'job-list', order: 20，inject face 暴露 hooks.jobs / watchRows / observe / killJob |
| package.json | 57–66 | dsh.client.inject 四个包；platform: web |
| README.md | 12, 28–38, 52–58 | 说明“一个 header control”、行/面板行为及源码分工 |

顶部计数没有独立 TopCount 组件；它就是 JobListAction 里的 countLabel。

## 2. serve job 的事实来源

- D:\dev\mcp\dsh-tba-preset\tba-tool-serve.js:14-15 定义 COMMAND = tba sub、LABEL = tba sub。
- 同文件 :175-193 用 ctx.jobs.start({ kind: "serve", label: LABEL, owner, ... }) 注册；返回 { kind: "serve", jobId, cwd }。
- D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-jobs\src\view.ts:64-74 定义 JobView.kind: string（开放字符串，注释明确浏览器 bundle 只能看到自己编译进来的 kind map）与 label: string。
- D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-api-job-controller\README.md:11,29：Client 安装 ctx.jobs；watchRows(sessionId) 维护 roster，observe 看输出，kill 停任务。内置插件 index.ts:43-49 展示了可直接照用的 inject face。

结论：job.kind === 'serve' 可稳定分流；无需从 label 猜。

## 3. 可用的 UI 扩展 API / slot / locale

### 3.1 Slot：可替换顶部整块

- Slot 名：conversation.session.header.actions。
- 声明：D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-client-ui-conversation\src\client\contract\slots.ts:253-258 — kind: 'list'、scope: 'session'；apply.ts:447 实际声明；ConversationSession.tsx:206 渲染。
- 契约：D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-cordis-client-runner\src\client\slot-catalog.ts:2036-2098。id 必填；文档原文：新 id 添加在旁边，复用已占用 id 进入同一 cell 并替换它。当前 occupants 明确含 client-ui-jobs JobListAction id 'job-list'（:2092）。
- 注入时机：D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-client-ui-renderer\src\client\registry.ts:194-203,209-270 — ctx.slots.inject(key, callback) 在声明已存在时同步运行；声明尚未存在则等待，声明出现/owner 重挂时重跑，随调用方 Cordis fiber 卸载。Catalog 通用规则（slot-catalog.ts:73-76）：注册必须包在 ctx.slots.inject 内；不要手传 priority，facade 自动分配且低于 shipped entry，后注册者在同 cell 胜出；外部 browser half 不能 import Harness Client 包，dsh.client.inject 只负责排序/授权。
- 因此：用 id: 'job-list' 注册自己的组件可以覆盖整个顶部 trigger + 菜单，不必改 DSH 安装源码。要保证排在内置 jobs 之后，可在 dsh.client.inject 包含 @deepseek-ai/dsh-client-ui-jobs（activation order），不要传 priority。

### 3.2 Locale service：不能直接覆盖 job 字典

- D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-client-locale\README.md:38-44：ctx.locale.register(ns, { zh, en, ... })，必须 zh/en；晚注册会热更新已挂载槽位；ctx.locale.bind(ns) 取翻译函数。
- src\client\index.ts:379-424：同一 (ns, locale) 重复注册直接 throw（locale namespace "job" already has locale "zh"），一个 namespace 的文本只有一个 owner。
- 结论：内置 ui-jobs 还活着时，不能靠“再注册一个 job 字典”把 count.idle.* 改成带两个计数的文案。可行做法是注册自己的 namespace（如 jobSplit）放新文案；旧文案用 ctx.locale.bind('job') 读取，不重复注册。
- 另一个可选但风险更高：用 bundle patch 定位 id: ui-jobs（row 在 D:\dsh\resources\app.asar\dsh\node_modules\@deepseek-ai\dsh-web-app\cordis.patch.yml:428-429）设 disabled: true，然后自己的插件接管 job 字典和 job-list cell。patch 方言见 references\composition-reference.md:9-13（无 insert 的 id 命中并替换字段；disabled 可开关）。这会失去内置完整行为，除非全量重写。

### 3.3 能否按 kind 分流

可以。替换组件的 inject face 复用内置写法：hooks: { jobs: ctx.jobs.state }、watchRows、observe、killJob。从 state.rows[sessionId] 过滤 job.kind === 'serve' 得监听数，其余为普通任务数；可进一步按 isLive 分运行中/已结束。返回插件对象声明 inject: ['jobs','slots','locale']。

## 4. 最小 bundle 方案（只给方案，不写实现）

目录建议 @local/job-split-ui：

- package.json
  - exports：'.' -> ./index.js、'./client' -> ./client.js、'./locale/*.json' -> ./locale/*.json；files 含 index.js/client.js/cordis.patch.yml/locale/*/docs/icon（按 host-plugin 参考 :31-48）。
  - dsh.bundle.patch: ./cordis.patch.yml。
  - dsh.client：platform: web、immediately: true；inject 至少列 @deepseek-ai/dsh-api-job-controller（ctx.jobs）、@deepseek-ai/dsh-client-locale（ctx.locale）、@deepseek-ai/dsh-client-ui-conversation（slot owner）、@deepseek-ai/dsh-client-ui-jobs（排序并保留其 job 字典）、以及 @deepseek-ai/dsh-client-ui-renderer（slot 服务）。照模板 templates/decoration/package.json:13-19。
- index.js：export function apply() {}，Host 半边无状态（模板同款）。
- cordis.patch.yml：一行插入：
  - insert:
      - id: job-split-ui
        name: '@local/job-split-ui'
- locale/zh.json / locale/en.json：必带 meta.title/description（host-plugin :33,39-43）；另建 jobSplit namespace，放 count.label、section.serve、section.jobs 等新文案；不要注册 job namespace。
- client.js：用 window.__ModuleLoader__.load({ id: '@local/job-split-ui', factory(require) { ... } })（references/ui-plugin.md:7-11；模板 templates/decoration/client.js:1-22）。React 从 require('react') 取，不装第二份。返回对象：inject: ['jobs','slots','locale']；apply(ctx) 里用 ctx.effect 注册 jobSplit 字典，并用 ctx.slots.inject('conversation.session.header.actions', () => ctx.slots.register({ name: 'conversation.session.header.actions', id: 'job-list', order: 20, locale: 'jobSplit', inject: ... }, SplitJobListAction))。SplitJobListAction 用 React.createElement + 组件内 style 元素（或主题 token CSS 变量），不 require primitives（practices :35；ui-plugin :13）。
- SplitJobListAction 的最小行为：接收 sessionId 与 injected jobs face；useEffect(() => watchRows(sessionId))；从 useJobs(state => state.rows[sessionId]) 取行；按 kind === 'serve' 分成两组；顶部一个 trigger 渲染组合文案；一个 portal 菜单内两段（“后台监听”“后台任务”），行仍可展开输出/停止则复用 observe/killJob 的最小逻辑，否则明确接受功能降级。原 job 字典用 bind('job') 取状态/时长等旧文案，避免重复注册。

## 5. 对“顶部一行显示”的直接回答

可以把 1 个后台任务 改成 1 个后台任务 · 1 个后台监听，不需要两个独立面板。

- 纯 locale 覆盖：做不到。count.idle.* 只有一个 {count} 占位；重复注册 job 会抛错；也没有把 serveCount 传进字典的入口。
- DOM/CSS 事后改字：不采用。practices :36 明确不要写组件外 DOM，且读别家 DOM/class 做定位被 ui-plugin :13 禁止。
- 推荐（最小且一致）：替换 job-list cell，仍是一个 trigger、一个菜单；顶部文案在组件里自己拼组合字符串，菜单里可按 kind 分两段。UI 壳最小，风险集中在“重写组件要保住菜单/输出/停止行为”。
- 两个独立面板（新增 id: serve-job-list）：是加法，不动内置组件，但内置计数仍把 serve 算进 后台任务，会重复；要消除重复就得再隐藏/禁用原组件，反而更碎、风险更高。只有确实需要一个与任务面板完全解耦的生命周期时才选它。
- 另一变体：bundle patch 禁用 ui-jobs 再完全接管 job namespace。能做到，但要自己承担全部行/输出/停止/无障碍行为，patch 还会改用户已有 composition，风险比同 id 替换高。

综上：首选“同 id 替换 job-list + 单 trigger 组合文案 + 菜单内按 kind 分段”。验证时至少检查：只有普通任务、只有 serve、两者并存、运行中优先计数、tooltip/aria-label 同步、菜单展开/停止/输出流不回退。

## 6. 已确认 / 未确认

已确认（INSTALL 0.2.2-rc.5 源码/文档）：
- 顶部文案在 JobListAction.tsx:500-503，由 count.idle.one/other 生成，没有独立 count 组件。
- serve job 由 dsh-tba-preset/tba-tool-serve.js:175-193 以 kind='serve'、label='tba sub' 注册；JobView.kind 是开放字符串。
- slot conversation.session.header.actions 是 list/session，id 复用已占用 cell 可替换；现有 occupant id='job-list'（slot-catalog.ts:2036-2098）。
- ctx.slots.inject(key, cb) 对声明存在/重现时机、重挂及卸载清理已确认（registry.ts:194-203,209-270）。
- ctx.jobs.state / watchRows / observe / killJob inject face 已由内置 jobs 插件 index.ts:43-49 确认。
- ctx.locale.register 同 (ns,locale) 重复注册会 throw（client-locale/src/client/index.ts:379-424）；不能覆盖 job 字典。

未确认（无 cordis_inspect_query / 未做浏览器现场核验）：
- 实际页面里 job-list cell 的 occupant 优先级和当前序号（预期后注册 externals 胜出，源码规则如此）。
- 新 bundle 安装后的激活时序与 client 模块加载结果（需插件装好并刷新页面后验证）。
- 替换组件后原菜单输出流/停止/无障碍行为是否完全保住（取决于实现完整度）。

REPORT=D:\dev\mcp\.archive-tmp\diag-ui-split.md; claim=none; status=ok
