// Host-level serve listener routes: the bridge registers them and reads the
// same registry that tba-tool-serve writes, without touching ctx.jobs.
import assert from 'node:assert/strict'
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = mkdtempSync(join(tmpdir(), 'tba-serve-routes-'))
process.env.TBA_DATA_DIR = root

// Host-level bridge with a fake webServer. ctx.root is the important part:
// preset scope cannot reliably resolve webServer via ctx.get.
const routes = new Map()
const webServer = {
  register({ path, handler }) {
    routes.set(path, handler)
    return () => routes.delete(path)
  },
}
let bridgeCleanup
const bridgeCtx = {
  logger: { info() {}, warn() {} },
  root: { webServer },
  on() {},
  interval() {},
  effect(fn) { bridgeCleanup = fn(); return () => bridgeCleanup?.() },
}
const { apply: applyBridge } = await import('../dsh-tba-bridge/index.js')
applyBridge(bridgeCtx, {})
assert.ok(routes.has('/tba-serve/listeners'), 'GET listeners route registered')
assert.ok(routes.has('/tba-serve/kill'), 'POST kill route registered')

// Load the preset serve tool with a minimal @deepseek-ai/dsh-tools stub.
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

const stream = () => {
  let text = ''
  return {
    push(chunk) { text += chunk },
    readFrom(from) { return { text: text.slice(from), nextOffset: text.length, lossy: false } },
  }
}
const makeProc = () => {
  const streams = { stdout: stream(), stderr: stream() }
  let resolveDone
  const done = new Promise((resolve) => { resolveDone = resolve })
  return {
    status: 'running', exitCode: null, signal: null, done, observed: streams,
    kill() { this.status = 'killed'; this.signal = 'SIGTERM'; resolveDone() },
    finish(code = 0) { this.status = 'completed'; this.exitCode = code; resolveDone() },
  }
}
const tools = new Map()
let proc
let serveCleanup
const serveCtx = {
  tools: { register: (tool) => tools.set(tool.name, tool) },
  workingDirectory: { ensure: async () => '/workspace' },
  shell: {
    resolve: (spec) => spec,
    execute: async () => { proc = makeProc(); return proc },
  },
  get: (key) => key === 'sandboxPolicy' ? { resolve: () => ({ mode: 'workspace-write' }) } : undefined,
  effect(fn) { serveCleanup = fn(); return () => serveCleanup?.() },
}
applyServe(serveCtx)
const started = await tools.get('serve_start').execute({}, {
  agent: { id: 'session-a', session: { id: 'session-a' } },
  signal: new AbortController().signal, callId: 'c', rootCallId: 'r',
})

const mkRes = () => ({
  statusCode: null, headers: {}, body: undefined, ended: false,
  setHeader(key, value) { this.headers[key] = value },
  end(body) { this.body = body; this.ended = true },
})

const listRes = mkRes()
routes.get('/tba-serve/listeners')({ method: 'GET' }, listRes)
assert.equal(listRes.statusCode, 200)
assert.equal(listRes.headers['content-type'], 'application/json; charset=utf-8')
const rows = JSON.parse(listRes.body)
assert.equal(rows.length, 1)
assert.deepEqual(
  { id: rows[0].id, kind: rows[0].kind, label: rows[0].label, status: rows[0].status },
  { id: started.jobId, kind: 'serve', label: 'tba sub', status: 'running' },
)

const payload = JSON.stringify({ job_id: started.jobId, reason: 'route test' })
const killReq = {
  method: 'POST',
  async *[Symbol.asyncIterator]() { yield Buffer.from(payload) },
}
const killRes = mkRes()
await routes.get('/tba-serve/kill')(killReq, killRes)
assert.equal(killRes.statusCode, 200)
const outcome = JSON.parse(killRes.body)
assert.equal(outcome.outcome, 'cancellation-requested')
assert.equal(outcome.job.status, 'stopping')
assert.equal(proc.status, 'killed')

serveCleanup?.()
bridgeCleanup?.()
console.log('SERVE_ROUTES_OK')
