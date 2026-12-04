// session 变更重起 listener + bridge 按 cwd 取 sessionId
import assert from 'node:assert/strict'
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = mkdtempSync(join(tmpdir(), 'tba-session-restart-'))
process.env.TBA_DATA_DIR = root
process.env.TBA_BRIDGE_TOKEN = 'test-bridge-token'

const routes = new Map()
const webServer = {
  register({ path, handler }) {
    routes.set(path, handler)
    return () => routes.delete(path)
  },
}
let bridgeCleanup
const { apply: applyBridge } = await import('../dsh-tba-bridge/index.js')
applyBridge({
  logger: { info() {}, warn() {} },
  root: { webServer },
  on() {},
  interval() {},
  effect(fn) { bridgeCleanup = fn(); return () => bridgeCleanup?.() },
}, {})
assert.ok(routes.has('/tba-bridge/session'), 'GET session route registered')

const stub = join(root, 'node_modules', '@deepseek-ai', 'dsh-tools')
mkdirSync(stub, { recursive: true })
writeFileSync(join(stub, 'package.json'), JSON.stringify({
  name: '@deepseek-ai/dsh-tools', version: '0.0.0', type: 'module',
  main: 'index.js', exports: { '.': './index.js' },
}))
writeFileSync(join(stub, 'index.js'), [
  'export class ToolArgsError extends Error {}',
  'export class ToolContextUnavailableError extends Error {}',
  'export const defineTool = (tool) => tool',
].join('\n'))
copyFileSync(new URL('../dsh-tba-preset/tba-tool-serve.js', import.meta.url), join(root, 'tba-tool-serve.js'))
const { apply: applyServe } = await import(pathToFileURL(join(root, 'tba-tool-serve.js')).href)

const specs = []
const procs = []
const makeProc = () => {
  let resolveDone
  const done = new Promise((r) => { resolveDone = r })
  const proc = {
    status: 'running', exitCode: null, signal: null, done,
    kill() { this.status = 'killed'; this.signal = 'SIGTERM'; resolveDone() },
    readOutput: () => ({ text: '', nextOffset: 0, lossy: false }),
  }
  procs.push(proc)
  return proc
}
const tools = new Map()
let serveCleanup
applyServe({
  tools: { register: (tool) => tools.set(tool.name, tool) },
  workingDirectory: { ensure: async () => '/workspace' },
  shell: { resolve: (spec) => { specs.push(spec); return spec }, execute: async () => makeProc() },
  get: (key) => key === 'agents' ? agentRegistry : undefined,
  effect(fn) { serveCleanup = fn(); return () => serveCleanup?.() },
})

const rootA = { id: 'session-a', session: { header: { id: 'session-a' } } }
const agents = new Map([[rootA.id, rootA]])
const agentRegistry = { get: (id) => agents.get(id), list: () => [...agents.values()] }
const run = (agent) => ({
  agent,
  signal: new AbortController().signal, callId: 'c', rootCallId: 'r',
})
const first = await tools.get('serve_start').execute({}, run(rootA))
assert.equal(specs[0].env.DSH_SESSION_ID, 'session-a')

// 子代理按 AGENTS.md 也调 serve_start，但只能复用 root listener。
const childB = {
  id: 'session-b',
  session: { header: { id: 'session-b', origin: 'subagent', delegationDepth: 1, parentSession: 'session-a' } },
}
const child = await tools.get('serve_start').execute({}, run(childB))
assert.equal(child.jobId, first.jobId, '子代理不得重绑 root listener')
assert.equal(specs.length, 1)
assert.equal(procs[0].status, 'running', 'root listener 不能被子代理停掉')

const reused = await tools.get('serve_start').execute({}, run(rootA))
assert.equal(reused.jobId, first.jobId, '同会话应复用')
assert.equal(specs.length, 1)

// root 会话变更仍应重起 listener。
const rootC = { id: 'session-c', session: { header: { id: 'session-c' } } }
agents.set(rootC.id, rootC)
const restarted = await tools.get('serve_start').execute({}, run(rootC))
assert.notEqual(restarted.jobId, first.jobId, 'root 会话变更必须重起 listener')
assert.equal(specs[1].env.DSH_SESSION_ID, 'session-c')
assert.equal(procs[0].status, 'killed', '旧 root listener 应被停掉')

const mkRes = () => ({
  statusCode: null, headers: {}, body: undefined,
  setHeader(k, v) { this.headers[k] = v },
  end(body) { this.body = body },
})
const handler = routes.get('/tba-bridge/session')
const req = (headers) => ({ method: 'GET', headers, socket: { remoteAddress: '127.0.0.1' } })
let res = mkRes()
handler(req({ 'x-tba-bridge-token': 'test-bridge-token', 'x-tba-workdir': '/workspace' }), res)
assert.equal(res.statusCode, 200, res.body)
assert.equal(JSON.parse(res.body).sessionId, 'session-c')

res = mkRes()
handler(req({ 'x-tba-bridge-token': 'bad', 'x-tba-workdir': '/workspace' }), res)
assert.equal(res.statusCode, 401)

res = mkRes()
handler(req({ 'x-tba-bridge-token': 'test-bridge-token', 'x-tba-workdir': '/other' }), res)
assert.equal(res.statusCode, 404)

serveCleanup?.()
bridgeCleanup?.()
console.log('SESSION_RESTART_OK')
