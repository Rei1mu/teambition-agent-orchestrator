# free · routing group 实时路由核查报告

- 查询时间：trace.now = 2026-11-24T04:26:12+08:00（seq=489175）
- 网关：http://127.0.0.1:3425 ；只读 GET，未设置 MAGPIE_GATEWAY_KEY，四个端点均 HTTP 200
- 端点：/v1/magpie/trace、/v1/magpie/accounts、/v1/magpie/statusline、/v1/magpie/quotas

## 结论（直白版）

1. **现在**：free · routing group 实际路由到 **WorkBuddy AI 的 ksai0721 账号**，真实模型 **hy4flash-free**（服务端返回名 hy4-flash-free）。provider=workbuddy-ai，account id=96c2aa2c43931f77。
2. **有没有换账号/模型**：**当前 trace 里未见切换**。trace 返回的 60 条路由（2026-11-24 02:08:21 → 04:26:01）中，58 条属于 group/free，签名全部一致：`workbuddy-ai/hy4flash-free | who=ksai0721 | id=workbuddy-ai | provider=workbuddy-ai`，无时间线可列。

## 1. 当前实际路由（trace 最新一条 seq=489175，time=2026-11-24T04:26:01.6672819+08:00）

```json
{
  "model": "group/free",
  "provider": "workbuddy-ai",
  "usage": [{"provider": "workbuddy-ai", "model": "hy4flash-free", "credits": 0}],
  "group": {
    "id": "free", "ref": "group/free", "name": "free", "routing": "free", "affinity": "",
    "members": ["workbuddy-ai/hy4flash-free", "workbuddy/hy4flash-free", "workbuddy/hy4flash"]
  },
  "affinity": {"mode": "", "turn": 2, "within": true, "last": "workbuddy-ai", "lastTurn": 2,
    "at": "2026-11-24T04:26:00.3036167+08:00", "cacheRead": 11200, "kept": true, "why": "turn"},
  "order[0]": {"id": "workbuddy-ai", "provider": "workbuddy-ai", "name": "WorkBuddy AI",
    "who": "ksai0721", "kind": "account", "agent": "workbuddy-ai", "plan": "Free plan",
    "model": "hy4flash-free", "routing": "free", "free": true},
  "tries": [{"id": "workbuddy-ai", "model": "hy4flash-free", "effort": "high",
    "status": 200, "served": "hy4-flash-free"}],
  "served": "hy4-flash-free"
}
```

accounts 接口对应账号（脱敏后无敏感串，原样列出）：

```json
{"provider":"workbuddy-ai","providerName":"WorkBuddy AI","id":"96c2aa2c43931f77",
 "pin":"workbuddy-ai/96c2aa2c43931f77","kind":"account","label":"ksai0721",
 "user":"ksai0721","plan":"Free plan","on":true}
```

statusline 里该账号：`workbuddy-ai ksai0721 Credits 0% Extra credits 0% Total credits 0%`。
quotas 里该账号：Credits 0/100、Extra credits 0/310、Total credits 0/410，未耗尽。

## 2. 是否换过：trace 历史序列

同一 group（free）的 usage 签名统计：

```
workbuddy-ai/hy4flash-free | who=ksai0721 | id=workbuddy-ai | provider=workbuddy-ai
  => count=58, first=2026-11-24 02:08:36 seq=478874, last=2026-11-24 04:26:01 seq=489175
```

58/58 全部相同 → **当前 trace 里未见切换**，没有 A→B 时间线。affinity.last 也始终是 workbuddy-ai（why 在 turn / cache / cold / first 之间变化，但那是缓存亲和策略，不是换账号换模型）。

trace 里另有 2 条**不属于 free group** 的路由（说明其他 group 确实在用别的模型，但与 free 无关）：

```
04:14:38 seq=485490 model=group/auto-hy4flash                    provider=workbuddy        usage=workbuddy-ai/hy4flash            who0=rei1mu  id0=workbuddy-ai@rei1mu
04:14:39 seq=485497 model=group/auto-deepseek-v4-1-flash-free    provider=opencode-zen-free usage=opencode-zen-free/deepseek-v4.1-flash-free who0=API key id0=opencode-zen-free
```

## 3. 边界说明

- trace 端点只返回最近 60 条（约 2 小时 17 分窗口：02:08:21–04:26:01），更早历史不在此端点返回范围内。因此准确表述是"**当前 trace 窗口内未见切换**"，不能证明更早从未换过。
- `totals.rerouted=11` 是网关全局重路由计数，trace 未把这些重路由归到 free group 的具体切换事件，不能据此推断 free 换过。
- order 里还列出 workbuddy-ai@rei1mu、workbuddy/Otonashi、150/151/156**** 等候选，group.members 有 3 个（hy4flash-free / hy4flash-free / hy4flash），但当前 usage 只落在 workbuddy-ai + hy4flash-free 这一项。
