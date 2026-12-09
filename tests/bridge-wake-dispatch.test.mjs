// wake with briefPath/localId must dispatch a task-out subagent via activation,
// and must NOT inject the same task into lead (no double wake). Final answer wakes root once.
import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const root = mkdtempSync(join(tmpdir(), 'tba-bridge-wake-dispatch-'))
process.env.TBA_DATA_DIR = root
process.env.TBA_BRIDGE_TOKEN = 'test-token'
const localId = 'mortis-abc123'
const tag = 'a12'
const chatLocalId = 'mortis-chat-1'
const chatTag = 'qq-1081241203'
const briefPath = join(root, 'briefs', localId + '.md')
mkdirSync(join(root, 'briefs'), { recursive: true })
writeFileSync(briefPath, '===== 给子代理的任务简报（自包含）=====\n\n## 任务正文\nQQ 消息正文\n\n# 项目: p1\n', 'utf8')
const chatBriefPath = join(root, 'briefs', chatLocalId + '.md')
writeFileSync(chatBriefPath, '===== Koishi 聊天代理简报（自包含）=====\n代理名称: ' + chatTag + '\n来源(from): 1081241203\nbotid: qq:9001\n\n## 任务正文\n群里有人问好\n\n## 角色设定（mortis persona.lua system_prompt）\n你是 mortis。\n\n## 聊天回复规则\n最终答复必须以 smsg(1081241203,qq:9001,消息正文) 输出；媒体标记原样保留。\n\n## 最近聊天记录\nuser: 你好\n', 'utf8')

const routes = []
const starts = []
const steers = []
const eventHandlers = []
const parent = {
  id: 's-lead',
  session: {
    id: 's-lead',
    header: { origin: 'root', delegationDepth: 0 },
  },
  steer(msg) { steers.push({ scope: 'parent', msg }) },
}
const subagents = {
  getProvider(name) { return name === 'spawn' ? { name: 'spawn' } : undefined },
  async listDescendants() { return [] },
  async sendMessage() { throw new Error('unexpected reuse') },
  async startActivation(spec) {
    starts.push(spec)
    return { childId: spec.name === chatTag ? 'child-chat' : 'child-wake', name: spec.name }
  },
}
const services = {
  agents: { get: (id) => id === parent.id ? parent : undefined, list: () => [parent] },
  subagents,
}
const ctx = {
  logger: { info() {}, warn() {} },
  on(name, handler) { if (name === 'session/event') eventHandlers.push(handler) },
  interval() {},
  effect(fn) { fn() },
  get(name) { return services[name] },
}
const webServer = { register(spec) { routes.push(spec); return () => {} } }
services.webServer = webServer

const { apply } = await import('../dsh-tba-bridge/index.js')
apply(ctx, {})
const wakeRoute = routes.find((r) => r.path === '/tba-bridge/wake')
assert.ok(wakeRoute, '必须注册 /tba-bridge/wake exact route')

const makeReq = (payload) => ({
  method: 'POST',
  socket: { remoteAddress: '127.0.0.1' },
  headers: { 'content-type': 'application/json', 'x-tba-bridge-token': 'test-token' },
  async *[Symbol.asyncIterator]() { yield Buffer.from(JSON.stringify(payload), 'utf8') },
})
const makeRes = () => ({
  statusCode: 0,
  headers: {},
  body: '',
  setHeader(k, v) { this.headers[k.toLowerCase()] = v },
  end(chunk) { this.body = chunk ?? ''; return this },
})

const res = makeRes()
await wakeRoute.handler(makeReq({
  sessionId: parent.id,
  taskId: localId,
  localId,
  briefPath,
  source: 'mortis',
  tag,
  kind: 'mortis-task',
  text: 'QQ 消息正文',
}), res)
assert.equal(res.statusCode, 200, res.body)
assert.deepEqual(JSON.parse(res.body), { ok: true, reused: false, name: tag, childId: 'child-wake' })
assert.equal(starts.length, 1, 'briefPath+localId 必须触发 activation')
assert.equal(starts[0].name, tag)
assert.equal(starts[0].label, 'mortis:' + localId)
assert.equal(starts[0].prompt[0].text, 'DISPATCH ' + tag + ' ' + localId + '\n\nQQ 消息正文')
assert.equal(steers.length, 0, '任务外派活不能再 deliverOne 唤醒 lead（避免双 wake）')
assert.equal(JSON.parse(readFileSync(join(root, '_bridge-status.json'), 'utf8')).phase, 'wake-dispatch-activated')

// mortis-chat：brief 注入禁令，activation 用 caller delivery（不向 lead 投递结算通知）。
const chatRes = makeRes()
await wakeRoute.handler(makeReq({
  sessionId: parent.id,
  taskId: chatLocalId,
  localId: chatLocalId,
  briefPath: chatBriefPath,
  source: 'mortis-chat',
  tag: chatTag,
  kind: 'mortis-task',
  text: '群里有人问好',
}), chatRes)
assert.equal(chatRes.statusCode, 200, chatRes.body)
assert.equal(starts.length, 2, '聊天 wake 也必须触发 activation')
assert.equal(starts[1].delivery, 'caller', '聊天子代理禁止 parent delivery')
assert.equal(starts[1].name, chatTag)
assert.equal(starts[1].prompt[0].text.includes('群里有人问好'), true)
assert.equal(starts[1].prompt[0].text.includes('禁止调用 send_message'), true)
assert.equal(starts[1].prompt[0].text.includes('禁止向 lead 汇报'), true)
assert.equal(starts[1].prompt[0].text.includes('smsg(1081241203,qq:9001,消息正文)'), true)
assert.equal(starts[1].prompt[0].text.includes('DISPATCH'), false, '聊天 brief 不塞 DISPATCH 协议')
assert.equal(steers.length, 0, '聊天派活仍不唤醒 lead')

// 聊天子代理 final 必须显式 smsg：原样写 outbox，不回灌 lead。
const chatAssistant = (text) => ({ type: 'assistant/message', data: { message: { content: [{ type: 'text', text }] } } })
const chatCompleted = () => ({ type: 'turn/end', data: { reason: { kind: 'completed' } } })
const chatChild = { id: 'child-chat', name: chatTag, header: { origin: 'subagent' } }
const chatMsg = '群里最终答复 [pic=C:\\Users\\user\\tba\\pic\\a1.jpg]'
for (const handler of eventHandlers) {
  await handler(chatChild, chatAssistant('这句不能当答复'))
  await handler(chatChild, chatAssistant(`smsg(1081241203,qq:9001,${chatMsg})`))
  await handler(chatChild, chatCompleted())
}
const outboxPath = join(root, 'mortis-outbox', chatLocalId + '.json')
const outbox = JSON.parse(readFileSync(outboxPath, 'utf8'))
assert.equal(outbox.text, chatMsg)
assert.equal(outbox.type, 'smsg')
assert.equal(outbox.from, '1081241203')
assert.equal(outbox.botid, 'qq:9001')
assert.equal(outbox.platform, 'qq')
assert.equal(outbox.msg, chatMsg)
assert.equal(steers.length, 0, 'smsg 不能唤醒 lead')

// 不带 briefPath/localId 时保持原 wake 行为。
const plainRes = makeRes()
await wakeRoute.handler(makeReq({ sessionId: parent.id, kind: 'reply', text: '普通回复' }), plainRes)
assert.equal(plainRes.statusCode, 200, plainRes.body)
assert.equal(steers.length, 1, '普通 wake 仍应唤醒 lead')
assert.match(steers[0].msg.content[0].text, /\[tba 回复\]/)

// 子代理完成：finalRecorder 只回 wake root lead 一次。
const childSession = { id: 'child-wake', name: tag, header: { origin: 'subagent' } }
const assistant = (text) => ({ type: 'assistant/message', data: { message: { content: [{ type: 'text', text }] } } })
const completed = () => ({ type: 'turn/end', data: { reason: { kind: 'completed' } } })
for (const handler of eventHandlers) {
  await handler(childSession, assistant('任务已完成'))
  await handler(childSession, completed())
}
assert.equal(steers.length, 2, '最终答复只再 wake 一次')
assert.match(steers[1].msg.content[0].text, /\[子代理完成\] taskId=mortis-abc123 aN=a12/)

rmSync(root, { recursive: true, force: true })
console.log('bridge wake task-out dispatch tests passed')
