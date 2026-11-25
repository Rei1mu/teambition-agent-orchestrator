# 用量插件去掉缓存写入计费 — 修正报告

- claim: `clm-18ea690882545bb8-0`
- 项目: tba-cli / 插件 `dsh-client-ui-chat-cost`（fork 包 `@deepseek-ai/dsh-client-ui-chat`, 0.2.2-rc.5）
- 时间: 2026-11-23

## 依据

用户已核实腾讯云官方 Hy4 flash 价格：输入 0.5 元/1M、输出 2 元/1M、缓存命中 0.02 元/1M；缓存写入 5min / 1h 均为 `-`（不计费）。
旧公式把 `cacheWriteTokens` 按 0.5 元/1M 计入，属错误，已去除。

## 改动清单（函数 / 文案）

| 文件 | 位置 | 改动 |
| --- | --- | --- |
| `cost.js` | `formatUsageCost` | 删 `cacheWrite` 变量与 `+ cacheWrite/1e6*0.5`；现为 `uncached*0.5 + cacheRead*0.02 + output*2`（每 1M tok） |
| `src/client/chat/TurnUsagePanel.tsx` | `formatUsageCost` | 同上删缓存写入项 |
| `src/client/chat/TurnUsagePanel.tsx` | `USAGE_COST_FORMULA` | 文案改为 `未缓存输入×0.5 + 缓存读取×0.02 + 输出×2（每 1M tok）` |
| `src/client/chat/StatsPills.tsx` | `formatUsageCost` | 删 `+ usage.cacheWriteTokens/1e6*0.5` |
| `src/client/chat/StatsPills.tsx` | `USAGE_COST_FORMULA` | 同上更新文案（两个对话框共用同一新公式） |
| `lib/client.js` | 编译产物 `formatUsageCost` + `USAGE_COST_FORMULA` | 同步同步两处（成本计算 + 展示公式），保持与 src 一致 |
| `cost.test.mjs` | 新增 `cache write tokens are never billed` | `cacheWriteTokens: 1_000_000` 时成本仍与 0 相同，且为 `{ cost: '0.0154', credits: '0.22' }` |

## 明确保留（未改动）

- 对话框中的「缓存写入」token 行：`TurnUsagePanel.tsx` 的 `usage.cacheWriteTokens !== undefined` 分支、`StatsPills.tsx` 的 `!== 0` 分支均保留，仅金额不再计入。
- 会话总用量：`billedInputTokens` 仍为 `uncached + cacheRead + cacheWrite`，`会话token总用量` 文案不变。
- 底部费用/积分：两个对话框的 `data-turn-usage-cost` / `data-session-usage-cost` 行及 `￥cost/credits积分` 展示不变。
- 两处公式文案行仍显示，只是删去「缓存写入×0.5」项。
- `message.turnUsage.cacheWrite` 各语言 locale 文案、token 归一化/聚合链均未动。

## 验证

命令（工作目录 `dsh-client-ui-chat-cost`）：`node --test cost.test.mjs` + `node --check lib/client.js`

最后几行输出：

```
✔ Hy4 flash cost and credits (0.9193ms)
✔ label keeps two spaces and has no approx sign (0.2186ms)
✔ cache write tokens are never billed (0.135ms)
ℹ tests 3
ℹ pass 3
ℹ fail 0
EXIT=0
```

编译产物逐项核对（全 PASS）：旧 `cacheWrite/1e6*0.5` 与旧公式文案已消失；新成本表达式与新公式文案存在；两个对话框的缓存写入 token 行、费用行、会话总用量文案、`billedInputTokens` 原样保留。

## 未做

未重启 dsh / 未做 live UI 刷新验证：子代理运行在 dsh 会话内部，重启宿主会终止当前会话；插件 `lib/client.js` 的改动需完全退出并重启 dsh（或确认 dev:web watcher 在跑）后才会出现在界面上。请 lead/用户按常规流程重启后验收。
