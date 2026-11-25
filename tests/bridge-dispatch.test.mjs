// Tests dsh-tba-bridge POST /tba-bridge/dispatch -> reuse existing aN or startActivation.
// Fake Cordis context: no DSH process needed; verifies exact route + payload plumbing.
import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const root = mkdtempSync(join(tmpdir(), 'tba-bridge-dispatch-'))
process.env.TBA_DATA_DIR = root
process.env.TBA_BRIDGE_TOKEN = 'test-token'
const taskId = 'task-a11'
const brief = 'OK 子任务简报\n第一步：读代码\n第二步：跑测试'
mkdirSync(join(root, 'briefs'), { recursive: true })
writeFileSync(join(root, 'briefs', taskId + '.md'), brief, 'utf8')

const routes = []
const starts = []
const sends = []
const appended = []
const parent = {
  id: 's-lead',
  session: {
    id: 's-lead',
    header: { origin: 'root', delegationDepth: 0 },
    append(type, data) { appended.push({ scope: 'parent', type, data }) },
  },
}
const childTargetId = 'child-existing-a11'
const childSession = {
  append(type, data) { appended.push({ scope: 'child', type, data }) },
}
let descendants = []
const subagents = {
  getProvider(name) { return name === 'spawn' ? { name: 'spawn' } : undefined },
  async listDescendants() { return descendants },
  async sendMessage(sender, targetId, content, options) {
    sends.push({ sender, targetId, content, options })
    return 'msg-' + sends.length
  },
  async startActivation(spec) {
    starts.push(spec)
    return { childId: 'child-a11', name: spec.name }
  },
}
const services = {
  agents: { get: (id) => id === parent.id ? parent : undefined, list: () => [parent] },
  subagents,
  sessions: { get: (id) => id === childTargetId ? childSession : undefined },
}
const ctx = {
  logger: { info() {}, warn() {} },
  on() {},
  interval() {},
  effect(fn) { fn() },
  get(name) { return services[name] },
}
const webServer = { register(spec) { routes.push(spec); return () => {} } }
services.webServer = webServer

const { apply } = await import('../dsh-tba-bridge/index.js')
apply(ctx, {})

const dispatchRoute = routes.find((r) => r.path === '/tba-bridge/dispatch')
assert.ok(dispatchRoute, '必须注册 /tba-bridge/dispatch exact route')
assert.equal(dispatchRoute.kind, 'exact')

const makeReq = (method, payload) => ({
  method,
  socket: { remoteAddress: '127.0.0.1' },
  headers: {
    'content-type': 'application/json',
    'x-tba-bridge-token': 'test-token',
  },
  async *[Symbol.asyncIterator]() {
    yield Buffer.from(JSON.stringify(payload), 'utf8')
  },
})
const makeRes = () => ({
  statusCode: 0,
  headers: {},
  body: '',
  setHeader(k, v) { this.headers[k.toLowerCase()] = v },
  end(chunk) { this.body = chunk ?? ''; return this },
})

const res = makeRes()
await dispatchRoute.handler(makeReq('POST', {
  sessionId: parent.id,
  tag: 'a11',
  taskId,
  title: '修 bridge 405 bug',
}), res)

assert.equal(res.statusCode, 200, res.body)
assert.deepEqual(JSON.parse(res.body), { ok: true, reused: false, name: 'a11', childId: 'child-a11' })
assert.equal(starts.length, 1, 'POST 后必须自动激活一个 subagent')
const spec = starts[0]
assert.equal(spec.provider, 'spawn')
assert.equal(spec.name, 'a11')
assert.equal(spec.label, '修 bridge 405 bug')
assert.equal(spec.delivery, 'parent')
assert.equal(spec.parent, parent)
assert.ok(Array.isArray(spec.prompt), 'prompt 必须是 ContentBlock[]')
assert.deepEqual(spec.prompt, [{ type: 'text', text: brief }])
assert.equal(JSON.parse(readFileSync(join(root, '_bridge-status.json'), 'utf8')).phase, 'dispatch-activated', 'debug 状态应记录 dispatch-activated')

// 方法不匹配必须明确 405，用于区分「路由没注册/版本旧」与 handler 内部错误。
const getRes = makeRes()
await dispatchRoute.handler(makeReq('GET', {}), getRes)
assert.equal(getRes.statusCode, 405)
assert.equal(getRes.headers.allow, 'POST')
assert.equal(starts.length, 1, 'GET 不应触发激活')

// 同名 aN 已存在 -> 直接 sendMessage 复用，不再 startActivation。
descendants = [{
    kind: 'child', id: childTargetId, name: 'a11', label: '旧标题',
    mode: 'continuable', provider: 'spawn', createdAt: 123,
    activity: 'inactive', parentId: parent.id, depth: 1, hasChildren: false,
  }]
const reuseRes = makeRes()
await dispatchRoute.handler(makeReq('POST', {
  sessionId: parent.id,
  tag: 'a11',
  taskId,
  title: '复用时新标题',
}), reuseRes)
assert.equal(reuseRes.statusCode, 200, reuseRes.body)
assert.deepEqual(JSON.parse(reuseRes.body), { ok: true, reused: true, name: 'a11', childId: childTargetId })
const appendedIdentity = appended.filter((e) => e.type === 'subagent/catalog' || e.type === 'subagent/descriptor')
assert.equal(appendedIdentity.length, 0, '同名复用绝不能追加 catalog/descriptor（会复制子代理）')
const catalogRows = [{ name: 'a11', childId: childTargetId, label: '旧标题' }]
assert.equal(catalogRows.filter((r) => r.name === 'a11').length, 1, '该 aN 在 catalog 里恰好一条')
assert.equal(starts.length, 1, '复用分支不该再 startActivation')
assert.equal(sends.length, 1, '复用分支必须 sendMessage')
assert.equal(sends[0].targetId, childTargetId)
assert.deepEqual(sends[0].content, [{ type: 'text', text: brief }])
assert.equal(JSON.parse(readFileSync(join(root, '_bridge-status.json'), 'utf8')).phase, 'dispatch-reused', 'debug 状态应记录 dispatch-reused')

rmSync(root, { recursive: true, force: true })
console.log('bridge dispatch reuse + auto-activation tests passed')
