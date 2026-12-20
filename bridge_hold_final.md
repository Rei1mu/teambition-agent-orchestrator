# Bridge 层「send_message 后暂扣 last answer」方案

## 1. 目标与判定信号

- 目标：子代理在某轮里通过 `send_message` 把消息转给别的 agent 时，bridge 不在该子代理 `turn/end(completed)` 后立刻把它的 last answer wake 给 lead；等协作链上出现「消息回到 lead」再补发。
- 判定信号不看助手文本，不解析 prompt，只看 DSH 已落盘的 relay 来源：`message.source.kind === 'agent-message'` 且 `message.source.form === 'relay'`。
- 入口复用 bridge 已有的全局 `agent/inbox/inserted` 监听：`message.source.senderSessionId` 就是调用 `send_message` 的子代理，监听回调里的 `agent` 是接收方。
- 改动范围只在 bridge 源码 `D:\dev\mcp\dsh-tba-bridge\index.js`；部署时同步到 `C:\Users\user\tba\presets\dsh-tba-bridge\` 并重启 DSH 生效。不改 subagent prompt、不改 AGENTS.md、不改实际代码。

## 2. 状态设计

全部放在 `createSubagentFinalRecorder` 闭包内，随 recorder 生命周期存在：

| 状态 | 结构 | 用途 |
| --- | --- | --- |
| `sentThisTurn` | `Map<childSid, { count, lastRecipientSid }>` | 标记该子代理本轮是否成功发出过 relay；每次 `turn/end` 读取后清除 |
| `relayEdges` | `Map<senderSid, Set<recipientSid>>` | 记录协作链，用于精确回溯上游 |
| `leadRelaySeen` | `Map<leadSid, { at, senderSid }>` | 记录「已有消息回 lead」，带短 TTL，避免旧 relay 误放行后续轮 |
| `held` | `Map<childSid, { payload, leadSid, expiresAt, timer, attempts }>` | 被暂扣的 last answer 投递载荷 |
| `HOLD_TTL_MS` | 常量，建议 120000 | 兜底超时后正常 wake |
| `LEAD_RELAY_TTL_MS` | 常量，建议 300000 | lead relay 记忆有效期 |

补充约束：

- `held` 的 key 用子代理 session id，与现有 `drafts` / `smsgs` 的 key 保持一致。
- 已有 `written` 去重集合继续保留；暂扣时不绕过去重，补发时直接调 `wakeFn`，不再走 `onSessionEvent` 的去重判断。
- `usageLine` 等原有 payload 字段原样透传，不改变 payload 结构。

## 3. 流程

### 3.1 记录 send_message

在全局 `agent/inbox/inserted` 监听里，先调用 recorder 新增的 `noteRelay({ agent, message })`，再执行原有 settlement-notice 摘除逻辑。

`noteRelay` 做三件事：

1. 校验 `source.kind/form`，取 `senderSessionId` 与接收方 agent id。
2. `sentThisTurn.set(senderSid, ...)` 并写 `relayEdges`。
3. 若接收方是 root session（`isRootSession(agent.session)`），写 `leadRelaySeen`，并触发放行。

### 3.2 拦截 last answer

在 `onSessionEvent` 的 `turn/end(completed)` 分支里，现有顺序保持：取 `explicit`、取 `answer`、查 `rec`、算 `mark` 与 `dup`。在构造 `subagentWakePayload` 和调用 `wakeFn` 之前插入判断：

- 若 `sentThisTurn.get(key)?.count > 0`，构造 payload 后调用 `holdFinal(key, payload, leadSessionId)`，记诊断 `final-answer-held-sendmsg`，然后 `return false`。
- 若同时 `leadRelaySeen` 仍有效，说明本轮已有消息回 lead，跳过暂扣，直接走原 `wakeFn`。
- 不论是否暂扣，读完 `sentThisTurn` 后都删除该 key；`turn/end` 非 completed 时也清除，避免跨轮污染。

### 3.3 放行

三种放行触发：

1. relay 直接进入 root：`noteRelay` 检测到接收方是 root，按 `leadSessionId` 放行该 lead 下所有 `held`；这是最小实现。
2. 协作下游子代理正常 wake 成功：在原 `wakeFn` 成功分支后调用 `releaseUpstream(key, leadSessionId, 'downstream-final')`，沿 `relayEdges` 反向找到所有曾把消息发给该子代理的上游，放行它们的 `held`。
3. 超时：`holdFinal` 挂 TTL timer，到期调用 `releaseOne(key, 'timeout')`，按普通 last answer 投递。

`releaseOne` 先 `held.delete(key)` 再清 timer，避免重入；`wakeFn` 成功记 `final-answer-held-released`，失败记 `final-answer-held-release-failed` 并允许一次短延迟重试。

## 4. 最小代码改动点

### 4.1 `createSubagentFinalRecorder`

在闭包内新增状态与四个内部函数：`noteRelay`、`holdFinal`、`releaseOne`、`releaseHeld` / `releaseUpstream`。返回值从：

`{ remember, find, onSessionEvent, tasks, drafts }`

扩展为：

`{ remember, find, onSessionEvent, noteRelay, tasks, drafts }`

伪代码：

```js
const sentThisTurn = new Map()
const relayEdges = new Map()
const leadRelaySeen = new Map()
const held = new Map()
const HOLD_TTL_MS = 120000
const LEAD_RELAY_TTL_MS = 300000

function noteRelay({ agent, message }) {
  const src = message?.source
  if (src?.kind !== 'agent-message' || src?.form !== 'relay') return
  const from = String(src.senderSessionId ?? '').trim()
  const to = String(agent?.id ?? agent?.session?.id ?? '').trim()
  if (!from || !to) return

  const prev = sentThisTurn.get(from) ?? { count: 0 }
  sentThisTurn.set(from, { count: prev.count + 1, lastRecipientSid: to })
  if (!relayEdges.has(from)) relayEdges.set(from, new Set())
  relayEdges.get(from).add(to)

  if (isRootSession(agent?.session)) {
    leadRelaySeen.set(to, { at: Date.now(), senderSid: from })
    void releaseHeld(to, 'lead-relay')
  }
}

function holdFinal(key, payload, leadSid) {
  if (held.has(key)) return
  const entry = { key, payload, leadSid, attempts: 0, expiresAt: Date.now() + HOLD_TTL_MS }
  entry.timer = setTimeout(() => void releaseOne(key, 'timeout'), HOLD_TTL_MS)
  entry.timer?.unref?.()
  held.set(key, entry)
  diag({ phase: 'final-answer-held-sendmsg', sessionId: key, leadSid, tag: payload.tag })
}

async function releaseOne(key, reason) {
  const entry = held.get(key)
  if (!entry) return
  held.delete(key)
  clearTimeout(entry.timer)
  try {
    const ok = await wakeFn(entry.payload)
    diag({ phase: ok ? 'final-answer-held-released' : 'final-answer-held-release-failed',
      sessionId: key, reason, attempts: entry.attempts })
    if (!ok && entry.attempts < 1) {
      entry.attempts += 1
      entry.timer = setTimeout(() => void releaseOne(key, 'retry'), 1000)
      entry.timer?.unref?.()
      held.set(key, entry)
    }
  } catch (error) {
    diag({ phase: 'final-answer-held-release-error', sessionId: key, reason,
      error: String(error?.message ?? error) })
  }
}

function releaseHeld(leadSid, reason, allowedSids = null) {
  for (const entry of [...held.values()]) {
    if (entry.leadSid !== leadSid) continue
    if (allowedSids && !allowedSids.has(entry.key)) continue
    void releaseOne(entry.key, reason)
  }
}

function releaseUpstream(fromSid, leadSid, reason) {
  const affected = new Set([fromSid])
  const queue = [fromSid]
  while (queue.length) {
    const cur = queue.shift()
    for (const [sender, targets] of relayEdges) {
      if (targets.has(cur) && !affected.has(sender)) {
        affected.add(sender)
        queue.push(sender)
      }
    }
  }
  void releaseHeld(leadSid, reason, affected)
}
```

### 4.2 `onSessionEvent`

在 `turn/end` 入口先清 `sentThisTurn`：

```js
const sent = sentThisTurn.get(key) ?? null
sentThisTurn.delete(key)
if (event?.type !== 'turn/end' || event.data?.reason?.kind !== 'completed') return false
```

在现有 `if (!leadSessionId) { ... return false }` 之后、`subagentWakePayload` 之前插入：

```js
const payload = subagentWakePayload({ ...rec, leadSessionId }, answer, usageLine)
const relay = leadRelaySeen.get(leadSessionId)
const relayFresh = relay && Date.now() - relay.at <= LEAD_RELAY_TTL_MS
if (sent?.count && !relayFresh) {
  holdFinal(key, payload, leadSessionId)
  return false
}
```

原 `wakeFn(payload)` 成功分支后追加：

```js
if (ok) void releaseUpstream(key, leadSessionId, 'downstream-final')
```

### 4.3 全局 `agent/inbox/inserted` 监听

当前监听在 recorder 创建之前注册。最小做法是加一个晚绑定函数：

```js
let noteRelayFromRecorder = () => {}

ctx.on('agent/inbox/inserted', ({ agent, message }) => {
  noteRelayFromRecorder({ agent, message })
  // 原有 settlement notice 摘除逻辑保持不变
}, { global: true, prepend: true })

const finalRecorder = createSubagentFinalRecorder({ ... })
noteRelayFromRecorder = (payload) => finalRecorder.noteRelay(payload)
```

若愿意重排，也可把 `deliverOne` 和 `finalRecorder` 的创建移到该监听之前，直接在监听内调用 `finalRecorder.noteRelay(...)`。两种等价，晚绑定改动更小。

## 5. 边界与失败处理

- **无下游 / 目标无效**：只有 inbox 真正收到 relay 才置位 `sentThisTurn`。若 `send_message` 解析目标失败、没有 inbox 事件，子代理 last answer 走原逻辑立即 wake，不需要额外兜底。
- **同一轮多次 send_message**：`count` 累加，只要 `count > 0` 就暂扣；`lastRecipientSid` 仅作诊断。
- **多轮子代理**：`sentThisTurn` 每次 `turn/end` 清一次；`leadRelaySeen` 用 TTL 防止上一轮的 relay 放行下一轮。
- **超时**：TTL 到期强制 `releaseOne(key, 'timeout')`，避免 lead 永久等不到结论。TTL 建议 120s，可提为 bridge 设置项。
- **报错**：`noteRelay` 全程 try/catch，异常只记诊断，不影响消息投递；`wakeFn` 抛错或返回 false 时释放状态并允许一次重试，避免 `held` 泄漏。
- **重复事件**：`written` 继续去重；`releaseOne` 先删 `held` 再 wake，重复 turn/end 或重复 relay 不会二次投递。
- **显式 smsg / mortis-chat**：这两条分支本来就不走 `wakeFn`，保持不变。
- **重启**：`held` 是内存态，重启后未补发的 last answer 不自动恢复。若需持久化，可把 `held` 最小字段写入 `persistPath` 旁车文件，启动时扫描超时项补发；这属于增强项，不在最小改动内。
- **协作链精确性**：最小实现按 `leadSessionId` 放行该 lead 下全部暂扣项；若要避免同一 lead 下无关子代理被连带放行，启用 `releaseUpstream` 的 `allowedSids` 精确模式即可，无需新增状态。

## 6. 验证要点

- 子代理只产出 final、不调用 send_message：行为与现状一致，立即 wake。
- 子代理 A 调 send_message 给 B，A 先完成：A 的 last answer 不 wake，记 `final-answer-held-sendmsg`。
- B 再 `send_message` 给 lead：A（及链路上游）的 held answer 被 wake，记 `final-answer-held-released`。
- B 不回 lead，而是自己 final 完成：B 的 wake 成功后触发 `releaseUpstream`，A 被补发。
- 全链沉默：TTL 到期 A 被补发，不悬挂。
- 注入 relay 来源伪造或非 relay 消息：不放行、不暂扣。
