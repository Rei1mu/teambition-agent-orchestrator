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
  get: () => undefined,
  effect(fn) { serveCleanup = fn(); return () => serveCleanup?.() },
})

const run = (sid) => ({
  agent: { id: sid, session: { header: { id: sid } } },
  signal: new AbortController().signal, callId: 'c', rootCallId: 'r',
})
const first = await tools.get('serve_start').execute({}, run('session-a'))
assert.equal(specs[0].env.DSH_SESSION_ID, 'session-a')
const second = await tools.get('serve_start').execute({}, run('session-b'))
assert.notEqual(second.jobId, first.jobId, '会话变更必须重起 listener')
assert.equal(specs.length, 2)
assert.equal(specs[1].env.DSH_SESSION_ID, 'session-b')
assert.equal(procs[0].status, 'killed', '旧会话 listener 应被停掉')

const reused = await tools.get('serve_start').execute({}, run('session-b'))
assert.equal(reused.jobId, second.jobId, '同会话应复用')
assert.equal(specs.length, 2)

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
assert.equal(JSON.parse(res.body).sessionId, 'session-b')

res = mkRes()
handler(req({ 'x-tba-bridge-token': 'bad', 'x-tba-workdir': '/workspace' }), res)
assert.equal(res.statusCode, 401)

res = mkRes()
handler(req({ 'x-tba-bridge-token': 'test-bridge-token', 'x-tba-workdir': '/other' }), res)
assert.equal(res.statusCode, 404)

serveCleanup?.()
bridgeCleanup?.()
console.log('SESSION_RESTART_OK')
