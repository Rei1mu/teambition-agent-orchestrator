# 排查报告：侧边栏展开卡死（只读，未改任何文件/配置/服务）

claim=clm-18eac8f24a0a2680-0  时间 2026-11-24 05:12-05:22 Asia/Shanghai

## 结论（证据到哪一步）
**未复现卡死，也未在 tba 代码里找到确定的死循环根因。** 当前 live GUI 截图（TEMP/dsh-win.png）显示左侧会话侧边栏已展开、顶部「1个后台任务 · 1个后台监听」正常渲染；DSH renderer（PID 21132）Responding=True；/tba-serve/listeners 返回 200（105 字节，1 条 running 的 tba sub）。DSH 安装里不存在 renderer 控制台错误日志（已查 AppData/@deepseek-ai/dsh-desktop、.dsh/sessions、dsh-mortis），无法直接拿到卡死栈。

用户「后台监听 UI 没实现好」的怀疑：**静态代码不支持这个判断**——监听 UI 的渲染/轮询逻辑没有同步阻塞、没有 setState 死循环；它与侧边栏展开是两条独立的 slot 链。

## 逐项证据

1. **监听 UI 实现（D:/dev/mcp/dsh-tba-preset/client.js，621 行，语法检查 exit 0）**
   - L600-612：注册 conversation.session.header.actions slot，id tba-listener-list / order 21，**不设 priority**（与内置 job-list order 20 并存，不覆盖）。
   - L23-45 useServeRows()：每秒 fetch /tba-serve/listeners，响应 JSON 与当前 rows 逐字比较，无变化不 setState；卸载清 timer。
   - L291-548 ServeListenerAction：所有 useEffect（L311 计时器、L330 外部点击/Escape、L350 聚焦、L358 hasRows 关闭、L362 expandedKey 清理、L367/L376 killPhase）都有明确依赖与清理，无循环依赖；L516 菜单 createPortal(..., document.body) + position:fixed + viewport fallback，符合 dsh-listener 红线。
   - inject face 为 hooks:{jobs:ctx.jobs.state} + killJob（仅 serve/POST /tba-serve/kill），与内置 dsh-client-ui-jobs/src/client/index.ts:37-51 同构。

2. **侧边栏展开是另一条独立链（DSH 安装源码 0.2.2-rc.5）**
   - dsh-client-ui-sidebar-right/src/client/index.ts:269-274：ExpandButton 注册在 conversation.session.header.corner（不是 header.actions），共享 sidebar store。
   - dsh-client-ui-sidebar-right/src/client/shortcuts.ts:27-42：sidebar.right.toggle 命令调 toggleExpanded()。
   - dsh-client-ui-layout/src/client/AppFrame.tsx:143-168：rAF-throttled ResizeObserver 只测 frame 宽度；L269-277 按 layoutInfo.sidebar/cols 算栅格，renderSlot('sidebar',...) 用 useMemo 稳定。
   - preset 全库 grep slots.inject 只出现 1 处（client.js:600，header.actions），没有任何 sidebar slot 注册。

3. **数据面不重**
   - GET http://127.0.0.1:49849/tba-serve/listeners -> 200，body 105 字节：一条 kind=serve / label=tba sub / status=running 的监听。无 output 字段（bridge index.js:208-218 publicServeJob），轮询比较开销可忽略。
   - bridge 路由注册 index.js:494-538（GET list / POST kill 均 exact route，handler 非阻塞）；serve 生命周期在 tba-tool-serve.js apply() 的 ctx.effect 里，无同步等待。

4. **进程/日志**
   - renderer PID 21132 CPU 累计 452s、WorkingSet 597MB、Responding=True；GPU PID 54792 CPU 222s；无崩溃转储（glob **/*crash* @ .dsh = 0）。高累计 CPU 来自 2:04 启动以来的多轮会话，不能证明卡死。
   - 最近 session 日志（sessions/--D-dev-mcp--/*.zstd，zstd -dc）扫 sidebar|卡死|freeze|Maximum update|Infinite loop|stack overflow 无命中；内容是别的调研任务。
   - toolcall-debug.log 35 行全是 11-13/11-16 旧记录，与本次无关。

5. **版本/安装一致性**
   - profile node_modules/@local/dsh-tba-preset 是指向 D:/dev/mcp/dsh-tba-preset 的 Junction，源码即生效副本；C:/Users/user/tba/presets 下无第二份 dsh-tba-preset 副本。
   - src/preset_install.rs:628-629 断言嵌入 client 含 tba-listener-list 且不含 job-list；顶部两个计数同时出现，说明内置 job-list（未覆盖）与新监听栏都在跑，符合预期。

## 最可能方向（未证实，供下一步验证）
1. **不是 tba 监听 UI**：侧边栏展开链（sidebar-right + layout ResizeObserver + Chat 组件）全在 DSH 内置包，与本项目注册点不交叉；卡死更像 DSH renderer 侧的大列表/布局抖动，而非顶部监听按钮。
2. **若确与监听有关**：唯一可疑交互是 client.js:311-316 在 open 且 hasLiveRow 时每秒 setNow 重渲染 + L23-45 每秒 fetch 并行；已有 1 条长期 running 监听时会持续轻量重绘当前 session 的 header。但当前实测正常，无证据表明它阻塞主线程。
3. **历史坑已修**：tba cap dsh-listener 红线 5/6（client 只认包根 entry、同 id slot 要 priority）现有代码已合规；旧版 id:job-list + priority:-1 覆盖内置在 docs/serve-listener-separate-column-report.md 已修复，当前不是该状态。

## 建议修法（本次不动手）
1. 让用户卡死时抓 DSH renderer 日志 / tba shot：确认是「整个窗口无响应」还是「仅侧边栏 DOM 卡住」，记下时间对应哪条 session。若窗口整体卡死，优先排查 DSH 内置 sidebar/layout，而非 tba preset。
2. 若要降风险，可把 client.js:23-45 轮询从每秒降到 2-3 秒，或仅在菜单 open 时轮询（当前组件挂载即常驻轮询）。这是缓解，不是已证实的根因修复。
3. 避免恢复「覆盖内置 job-list」的写法（priority:-1）——已知会放大 header 重渲染的旧坑。

## 改动
无（纯只读排查）。临时文件：TEMP/tba-sidebar-diag.png、TEMP/dsh-win.png（GUI 截图，未写入项目）。