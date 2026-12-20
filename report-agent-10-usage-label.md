# 子代理报告：用量标签改回用量

- 执行代理: agent-10
- 子任务 claim: clm-18ea6929a04f9670-0
- 汇报 claim: clm-18ea85fd4471a078-0
- 状态: ok

## 用户需求
底部 UsagePill 的「会话token总用量」改回「用量」，别占太大文字空间。
保留后面的 tok、￥/积分、缓存命中率；两个对话框中公式与费用不改。
同步 src/client/chat/StatsPills.tsx 与 lib/client.js 构建产物。

## 改动清单（函数 / 位置）
| 文件 | 位置 | 改动 |
| --- | --- | --- |
| dsh-client-ui-chat-cost/src/client/chat/StatsPills.tsx | UsagePill（memo）第 326 行，reading() 首个参数 | `会话token总用量` → `用量` |
| dsh-client-ui-chat-cost/lib/client.js | 第 19 行（minified bundle），UsagePill 对应 reading() | `会话token总用量` → `用量` |

保留内容：${totalText}（含 tok）、·￥${cost}/${credits}积分、cacheHitText（缓存命中率）。
两个对话框的 USAGE_COST_FORMULA、费用展示、TurnUsagePanel / 会话 dl 明细均未改动。

## 验证结果
### node --check lib\client.js
`CHECK_OK`，exit 0。

### node --test cost.test.mjs（最后 5 行）
```
ℹ tests 3
ℹ suites 0
ℹ pass 3
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 106.9771
```
exit 0。

### 旧文案命中
`会话token总用量` 在 dsh-client-ui-chat-cost 全目录 grep：**0 命中**。
新文案 `用量` 命中 2 处（src 与 lib 各 1），符合预期。

## 任务状态操作
- `tba note clm-18ea6929a04f9670-0 --text "..."` → 已追加到任务备注
- `tba ask clm-18ea6929a04f9670-0 --done` → 任务转「已解决」，邮件已发
