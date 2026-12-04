// serve_start 必须把当前 DSH 会话 id 显式传给 tba sub，否则 lead 标题会变成 lead: unknown。
import assert from 'node:assert/strict'
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = mkdtempSync(join(tmpdir(), 'tba-serve-session-env-'))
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
const { apply } = await import(pathToFileURL(join(root, 'tba-tool-serve.js')).href)

const tools = new Map()
const specs = []
let dispose
const makeProc = () => {
  let resolveDone
  const done = new Promise((r) => { resolveDone = r })
  return {
    status: 'running', exitCode: null, signal: null, done, observed: {},
    kill() { this.status = 'killed'; this.signal = 'SIGTERM'; resolveDone() },
    readOutput: () => ({ text: '', nextOffset: 0, lossy: false }),
  }
}
const ctx = {
  tools: { register: (tool) => tools.set(tool.name, tool) },
  workingDirectory: { ensure: async () => '/workspace' },
  shell: {
    resolve: (spec) => { specs.push(spec); return spec },
    execute: async () => makeProc(),
  },
  get: () => undefined,
  inject: (names, cb) => {
    if (names.includes('webApp')) cb({ webApp: { getAdvertisedUrl: () => 'http://127.0.0.1:51999' } })
    return () => {}
  },
  effect: (fn) => { dispose = fn(); return () => {} },
}
apply(ctx)
const run = (session) => ({
  agent: { id: 'lead', session },
  signal: new AbortController().signal, callId: 'c', rootCallId: 'r',
})

// 真实 DSH：agent.session.header.id 是 DSH_SESSION_ID 的权威来源。
await tools.get('serve_start').execute({}, run({ header: { id: 'session-real-id' } }))
assert.equal(specs[0].env.TBA_DSH_HOST_PID, String(process.pid), 'host PID 标记不能丢')
assert.equal(specs[0].env.DSH_SESSION_ID, 'session-real-id', 'env 必须带会话 id')
assert.equal(specs[0].dshEnv?.DSH_SESSION_ID, 'session-real-id', '受管 DSH_* 快照也必须带会话 id')
assert.equal(specs[0].env.DSH_WEB_URL, 'http://127.0.0.1:51999', 'env 必须带实际 Web origin')
assert.equal(specs[0].dshEnv?.DSH_WEB_URL, 'http://127.0.0.1:51999', '受管 DSH_* 快照也必须带 Web origin')

// 清理后兼容简化 stub 的 session.id 形状。
dispose?.()
await tools.get('serve_start').execute({}, run({ id: 'session-stub-id' }))
assert.equal(specs[1].env.DSH_SESSION_ID, 'session-stub-id')

console.log('SERVE_SESSION_ENV_OK')
