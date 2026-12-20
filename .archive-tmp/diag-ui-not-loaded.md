# DSH 顶部 UI 拆分未生效诊断（只读）

claim=none

## 结论

最可能原因不是 client 插件没加载，而是它加载后在同一 slot 单元里输给了内置 \`@deepseek-ai/dsh-client-ui-jobs\`：两边都用 \`conversation.session.header.actions\` 的 \`id: 'job-list'\`，而同 id 是“替换/阴影”单元，不是并列入口。inner cell 的胜出规则先比 \`priority\`（默认 0），再比 \`order\`（升序，越小越先）；内置注册 \`order: 20\`，自定义注册 \`order: 21\`，所以内置 \`job-list\` 始终排在前面并成为 active occupant。截图仍显示“3 个后台任务”正好是内置 JobListAction 的表现。

因此：\`@local/dsh-tba-preset/client.js\` 的分流代码很可能已执行并注册，但被同 id 的内置条目遮蔽；改 \`dsh.client.inject\` 或提高 bundle 加载顺序不能改变这个 slot cell 的胜负。

## 关键证据

### 1. 同 id 的胜负规则

- 已安装 Web shell 的 SlotCore（压缩产物）：\`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-web-frontend\\dist\\assets\\index-Ciz7DZxv.js:1\`
  - byte offset 593966：注册时 \`entries.sort()\` 对 list/hoc 用 \`(priority ?? 0) - (priority ?? 0) || (order ?? 0) - (order ?? 0)\`。
  - byte offset 594615：\`entriesOfSlot()\` 按该排序遍历，对每个 cell key（list 的 cell key 就是 \`options.id\`）只取第一个未 abdicated 的 entry；即“priority 小者胜，priority 相同时 order 小者胜”。
- 文档同样说明：\`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh\\docs\\subsystems\\slots.md:60-69\`：list 按 id 寻址；\`priority\` 是 shadowing rank，低值先运行/渲染；复用 shipped id 就是替换它的呈现。
- 槽位契约明确内置占用者：\`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-cordis-client-runner\\src\\client\\slot-catalog.ts:2036-2052\` 说明 \`conversation.session.header.actions\` 是 \`kind: 'list'\`，id 必填，“fresh id 才并列；reuse shipped id 会进入该 cell 并替换它”，occupants 包含 \`client-ui-jobs JobListAction id 'job-list'\`。

### 2. 双方注册参数

- 内置：\`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-client-ui-jobs\\src\\client\\index.ts:35-41\`：\`id: 'job-list'\`, \`order: 20\`；服务注入同为 \`['jobs','slots','locale']\`（同文件 :27）。
- 自定义：\`D:\\dev\\mcp\\dsh-tba-preset\\client.js:486-490\`：\`id: 'job-list'\`, \`order: 21\`，没有 \`priority\`，因此默认 0。结果必然是内置 entry 排在自定义 entry 前面并胜出。
- 自定义的分流逻辑本身正确：\`client.js:13-17, 189-192\` 把 \`kind === 'serve'\` 和旧式 \`tba sub\` pwsh/bash 行归为 listener，其余为 task；若它胜出，应显示“N 个后台任务 · M 个后台监听”。

### 3. \`dsh.client.inject\` 不能解决这个问题

- \`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh\\docs\\subsystems\\client-modules.md:76-80\`：boot graph 的 entries 是 module-graph order，且明确写着 “Cordis activation order is unrelated and remains owned by fiber service waiting”。
- \`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-client-modules\\src\\index.ts:551-575\`：\`orderByModuleGraph()\` 只按 \`external\` 建动态包边；不会按 \`dsh.client.inject\` 调整 slot 注册优先级。
- \`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-client-modules\\src\\client\\system.ts:269-277\`：\`inject\` 只用于“先让被注入包的脚本到达/注册 factory”，不是 Cordis slot election。
- 两边插件对象的 \`inject\` 都是 \`['jobs','slots','locale']\`，服务就绪后谁先注册由 entry/fiber 生命周期决定；即使自定义先注册，最终 winner 仍由 priority/order 决定，内置 \`20 < 21\` 依然赢。
- \`immediately: true\` 只表示 stage-one prefetch（\`...\\dsh\\docs\\subsystems\\client-modules.md:35, 84\` 与 \`...\\dsh-client-modules\\src\\client\\manifest.ts:64-65\`），不是更高 slot 优先级。

## 已排除的常见加载失败

- profile link 正常：\`C:\\Users\\user\\.dsh\\profiles\\desktop\\node_modules\\@local\\dsh-tba-preset\` 是 Junction，Target = \`D:\\dev\\mcp\\dsh-tba-preset\`。
- 包解析正常：从 profile 解析 \`@local/dsh-tba-preset/package.json\` 得到 \`D:\\dev\\mcp\\dsh-tba-preset\\package.json\`；解析 \`@local/dsh-tba-preset/client\` 得到 \`D:\\dev\\mcp\\dsh-tba-preset\\client.js\`；manifest 的 name/version/exports/dsh.client 与磁盘一致（version 1.1.8，\`./client -> ./client.js\`）。
- \`require('react-dom')\` 对外部 client module 可用：Web shell 平台 module table 的 \`qJ()\` 明确 seed 了 \`react\`、\`react-dom\`、\`react-dom/client\` 等（\`D:\\dsh\\resources\\app.asar\\dsh\\node_modules\\@deepseek-ai\\dsh-web-frontend\\dist\\assets\\index-Ciz7DZxv.js:1\`, byte offset ~1060949）。自定义 client 只 require \`react\`/\`react-dom\`，不需要 \`dsh.client.external\`，也没有 require Application/Host 私有模块 id。
- 加载/物化失败会被记录并按行报告（\`...\\dsh-client-modules\\src\\client\\system.ts:406-424\`, \`...\\dsh-client-modules\\src\\client\\entries.ts:80-88\`），但当前现象是内置 UI 正常显示，且同 id priority/order 规则足以解释，无证据指向 factory 抛错被静默吞掉。

## 最小可靠修法

只改一处：在 \`D:\\dev\\mcp\\dsh-tba-preset\\client.js:486-490\` 的 \`ctx.slots.register({...})\` 增加 \`priority: -1\`，保留 \`id: 'job-list'\` 和现有组件。

\`\`\`js
ctx.slots.register({
  name: 'conversation.session.header.actions',
  id: 'job-list',
  priority: -1,      // 新增：priority 默认 0，-1 保证压过内置 job-list
  order: 21,
  locale: NS,
  inject: () => ({ ... }),
}, SplitJobListAction)
\`\`\`

理由：winner 先比 priority 再比 order；\`-1 < 0\`，所以自定义 entry 成为 active occupant，内置同 id entry 仍在注册表但不渲染。这样“任务/监听拆分”完整接管顶部徽标，serve 不再计入“后台任务”。\`order: 21\` 可保留，不影响胜负。改完刷新 Web 页面验证；HMR 未刷新时再按既有流程重启验证。

备选（不推荐作为最小修法）：

1. 只把 \`order\` 改成小于 20（如 10）：在 priority 同为 0 时也能赢，但不如 \`priority: -1\` 稳，内置将来调 \`order\` 会再次压过。
2. 新增独立 id（如 \`serve-list\`）：只能增加第三个徽标，不能让内置 \`job-list\` 停止把 serve 计进任务；不满足“serve 不计入任务”。
3. patch/禁用内置 \`dsh-client-ui-jobs\`：能完全接管，但影响所有会话且需 bundle patch，风险和工作量都更大。
4. patch 内置 locale：只能改文案，改变不了分组计数语义。

## 未验证项

- 未做 live slot inspect / 控制台日志读取；无法逐字确认当前 active occupant 的 registrant。但截图 + 同 id 的 priority/order 规则已给出确定性解释。
- 未验证页面刷新后 \`priority: -1\` 的实际视觉效果；本次严格只读，未改文件、未安装、未重启、未杀进程。
- Web shell 的 SlotCore 位于压缩 bundle，证据以 byte offset 给出，无法给出可读源码行号；同规则在安装文档的 slots.md:60-69 有同源文字说明。

REPORT=D:\dev\mcp\.archive-tmp\diag-ui-not-loaded.md; claim=none; status=ok