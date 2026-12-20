# 子代理交回报告：改 tba 委派规则提示词

- claim_id: clm-18ea8b23b8d2a4dc-0
- 项目: tba-cli (6ae06170a7e3251f8323ead4)
- 改动文件: D:\dev\mcp\dsh-tba-preset\tba-delegation-rule.js（只改这一份）

## 改了什么

1. 删除英文短语 no claim means no delegation：RULE 常量里的该短语已去掉，顶部 Resident system rule 注释里的同一短语也已去掉。
2. Lead 段由 "Lead: dispatch only; never paste child output." 改为 "Lead: user comms and dispatch only; never do the work yourself."，没有加 tba sub rules 前缀。
3. 委派步骤（tba create/claim -> tba sub <claim_id> --agent-tag agent-N -> 传 DISPATCH 给 child）保留；Child 约定（details to file；最后 send_message('lead','<path>;<claim>;<status>')；then end）逐字保留。
4. 顶部注释同步为最终文本的可读换行版（4-7 行），不再含被删短语。

## 最终 RULE 文本（单行，精确）

To delegate, first tba create/claim a task to get claim_id, then run tba sub <claim_id> --agent-tag agent-N and pass the generated DISPATCH receipt to the child. Lead: user comms and dispatch only; never do the work yourself. Child: details to file; last call send_message('lead','<path>;<claim>;<status>'), then end.

## 怎么验证

- 用 read 工具复读 D:\dev\mcp\dsh-tba-preset\tba-delegation-rule.js 全文（24 -> 25 行）。
- 复读结果第 17 行与上方最终 RULE 逐字一致；第 3-7 行注释含完整最终文本换行版。
- 断言输出：VERIFY no_phrase_absent= true；VERIFY rule_exact= true。
- 未改动函数逻辑：apply(ctx) 仍只注册 systemPrompt.section，order 10250，text: RULE。改动函数清单：无（仅字符串常量与注释）。
- 纯文本常量改动，未跑编译/测试；按任务要求以 read 复读为准。
- 未改其它文件，未提交推送，未 done/close/ask。

## 任务备注

已通过 tba note clm-18ea8b23b8d2a4dc-0 --text 写入（exitCode 见上方执行记录）。
