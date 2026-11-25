# tool:jobs 提示词改写报告（agent-3 / clm-18ea883071f10a2c-0）

## 结论

按用户给的新句**逐字**替换内置 tool:jobs section 的收集句。没有注册同名 section，因此不会重蹈同 scope duplicate 抛错；job_* 工具与 section 其余文本全部保持内置原样。

新句（原文照抄）：
`Before giving a final answer, collect valid job_output only for regular job_* tasks; exclude serve_* (set wait: true only when you are genuinely blocked on it), and job_kill jobs that stopped mattering.`

## 改动文件清单

1. `dsh-tba-preset/jobs-prompt-fix.js`（新增）
   - `rewrite(assembly)`：找到 name 为 `tool:jobs` 的 section，把旧收集句替换为新句，其他 section 与字段原样返回。
   - `apply(ctx)`：在 preset scope 注册 `system-prompt/assemble` 瀑布监听；`ctx.on` 由 fiber 自动释放。DSH 的 `scopeTarget` 规则让祖先 scope 的监听器收到后代 agent 的 assemble 事件。
2. `dsh-tba-preset/cordis.patch.yml`
   - tba preset（原 61-62 行后）与 tbaptc preset（原 170-171 行后）各新增：
     `- id: jobs-prompt-fix` / `name: '@local/dsh-tba-preset/jobs-prompt-fix.js'`
   - 沿用已有 `exports: "./*": "./*"`，不需要改 package.json / peerDependencies / 依赖 / bundles。

## 为什么不用 shadow

内置 `@deepseek-ai/dsh-tool-jobs` 在 preset scope 注册 `tool:jobs`。同一 preset scope 再注册同名 section 会 duplicate 抛错；子 scope shadow 又无法覆盖 preset scope 的父层。assemble 瀑布改写是 dsh-plugin 能力红线内最小可行注入，不动 DSH 安装目录、不动官方包。

## persona suffix 复核

tba / tbaptc 的 persona suffix 已写着 `Never start or manage the tba sub listener with job_* or ps run_in_background`，语义本就是“serve 监听不归 job_* 管”，与新句一致，**未改动**。

## 验证（最后几行）

```
node --check D:\dev\mcp\dsh-tba-preset\jobs-prompt-fix.js   → exit 0

name=jobs-prompt-fix
Track every background job id you start. Before giving a final answer, collect valid job_output only for regular job_* tasks; exclude serve_* (set wait: true only when you are genuinely blocked on it), and job_kill jobs that stopped mattering.
other-unchanged=true

PyYAML: [('tba', 1), ('tbaptc', 1)]
```

PyYAML 同时确认整份 patch 语法有效、两个 preset 各挂 1 行 jobs-prompt-fix。逻辑单测确认只改 tool:jobs 文本、其他 section 引用不变。

## 需 lead 做的 live 验收

按 dsh-plugin 通用能力红线，插件/解析表改动必须**完全退出 DSH、确认无残留进程、非管理员重启、新建 tbaptc 会话**才生效。子代理在 host 内不能自杀式重启，所以 live 效果未在本会话自证。重启后新会话的系统提示词里应只有新句、无 `still-relevant job`；若仍看到旧句，先查 preset audit 是否报 `jobs-prompt-fix ... never started`。
