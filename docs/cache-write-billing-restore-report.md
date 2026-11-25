# 用量公式修正：缓存写入按推理输入价计费（回退上一轮误改）— 报告

- claim: `clm-18ea854ef119fd70-0`
- 项目: tba-cli / 插件 `dsh-client-ui-chat-cost`（fork 包 `@deepseek-ai/dsh-client-ui-chat`, 0.2.2-rc.5）
- 时间: 2026-11-23

## 结论（用户追问后确认）

上一轮把缓存写入当成免费是误读：腾讯云 Hy4 flash 价表「缓存写入」列的 `-` 表示**不单列缓存写入价**，并非免费；缓存写入按推理输入价 0.5 元/1M 计，也不等于缓存命中（0.02 元/1M）。
DSH 三个输入桶互斥，未命中缓存 = `inputTokens + cacheWriteTokens`，两者都按 0.5 元/1M。

恢复后的公式：

```
(未缓存输入 + 缓存写入)×0.5 + 缓存读取×0.02 + 输出×2（每 1M tok）
```

## 改动清单（函数 / 文案）

| 文件 | 位置 | 改动 |
| --- | --- | --- |
| `cost.js` | `formatUsageCost` | 恢复 `cacheWrite` 变量；成本改为 `(uncached + cacheWrite)/1e6*0.5 + cacheRead/1e6*0.02 + output/1e6*2` |
| `src/client/chat/TurnUsagePanel.tsx` | `formatUsageCost` | 同上恢复缓存写入项（与未缓存输入合并按 0.5 计） |
| `src/client/chat/TurnUsagePanel.tsx` | `USAGE_COST_FORMULA` | 文案改为 `(未缓存输入+缓存写入)×0.5 + 缓存读取×0.02 + 输出×2（每 1M tok）` |
| `src/client/chat/StatsPills.tsx` | `formatUsageCost` | `(usage.uncachedInputTokens + usage.cacheWriteTokens)/1e6*0.5 + ...` |
| `src/client/chat/StatsPills.tsx` | `USAGE_COST_FORMULA` | 同上更新文案，两对话框公式一致 |
| `lib/client.js` | 编译产物 `formatUsageCost` + `USAGE_COST_FORMULA` | 同步恢复成本项与展示文案 |
| `cost.test.mjs` | `cache write tokens bill at the inference input rate` | 替换上一轮「从不计费」断言：`cacheWriteTokens=1_000_000` 时成本增加 0.5 元、积分增加 `0.5/0.07`（显示值 7.36），并钉住 `{ cost: '0.5154', credits: '7.36' }` |

## 明确保留（未改动）

- 两个对话框中的「缓存写入」token 行仍显示（`cacheWriteTokens !== undefined` / `!== 0` 分支）。
- 会话总用量：`billedInputTokens` 仍为 `uncached + cacheRead + cacheWrite`，`会话token总用量` 文案不变。
- 底部费用/积分：两个对话框的 `data-turn-usage-cost` / `data-session-usage-cost` 行及 `￥cost/credits积分` 展示不变。
- 两处公式文案行仍显示；各语言 `message.turnUsage.cacheWrite` 文案、token 归一化/聚合链均未动。

## 验证

命令（工作目录 `dsh-client-ui-chat-cost`）：`node --test cost.test.mjs` + `node --check lib/client.js`

最后几行输出：

```
✔ Hy4 flash cost and credits (0.708ms)
✔ label keeps two spaces and has no approx sign (0.275ms)
✔ cache write tokens bill at the inference input rate (0.149ms)
ℹ tests 3
ℹ pass 3
ℹ fail 0
EXIT=0
```

静态核对：插件目录内旧文案 `未缓存输入×0.5` / `缓存写入×0.5` / 旧「never billed」测试已 0 命中；新公式在 `cost.js`、`StatsPills.tsx`、`TurnUsagePanel.tsx`、`lib/client.js` 共 6 处命中；bundle 中两个对话框 token 行、费用行、会话总用量均保留。

## 未做

未重启 dsh / 未做 live UI 刷新验证：子代理运行在 dsh 会话内部，重启宿主会终止当前会话。`lib/client.js` 的改动需完全退出并重启 dsh（或确认 dev:web watcher 在跑）后才会出现在界面上，请 lead/用户按常规流程重启后验收。
