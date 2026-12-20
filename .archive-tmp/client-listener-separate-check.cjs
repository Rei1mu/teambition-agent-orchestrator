(async () => {
const fs = require('fs')
const assert = require('assert')
const source = fs.readFileSync('dsh-tba-preset/client.js', 'utf8')
assert.ok(source.includes("'/tba-serve/listeners'"), 'listener HTTP source missing')
assert.ok(!source.includes("id: 'job-list'"), 'custom job-list override still present')
assert.ok(source.includes("id: 'tba-listener-list'"), 'listener slot missing')
let captured, effects = [], hookIndex = 0, stateQueue = [], fetchCalls = []
global.window = { __ModuleLoader__: { load(mod) { captured = mod } }, innerWidth: 1440, innerHeight: 900 }
global.document = {
  body: { kind: 'body' },
  head: { appendChild() {} },
  createElement(tag) { return { tag, setAttribute() {}, remove() {} } },
  addEventListener() {}, removeEventListener() {},
}
global.queueMicrotask = fn => Promise.resolve().then(fn)
global.fetch = async (url, init) => { fetchCalls.push({ url, init }); return { ok: true, json: async () => [] } }
const React = {
  createElement(type, props, ...children) { return { type, props: props || {}, children } },
  useEffect(fn) { effects.push(fn); return fn },
  useMemo(fn) { return fn() },
  useRef(value) { return { current: value } },
  useState(initial) { const i = hookIndex++; return [stateQueue[i] !== undefined ? stateQueue[i] : initial, () => {}] },
}
const ReactDOM = { createPortal(node, container) { return { portal: true, node, container } } }
function requireStub(name) { return name === 'react' ? React : name === 'react-dom' ? ReactDOM : (() => { throw new Error(name) })() }
new Function('window', 'document', 'require', source)(global.window, global.document, requireStub)
assert.equal(captured.id, '@local/dsh-tba-preset')
const plugin = captured.factory(requireStub)
let slot
const ctx = {
  effect(fn) { fn(); return () => {} },
  locale: { register() { return () => {} } },
  slots: {
    inject(name, factory) { return factory() },
    register(spec, component) { slot = { spec, component }; return () => {} },
  },
  jobs: { state: { marker: 'jobs-state' } },
}
plugin.apply(ctx)
assert.equal(slot.spec.name, 'conversation.session.header.actions')
assert.equal(slot.spec.id, 'tba-listener-list')
assert.equal(slot.spec.order, 21)
assert.equal(slot.spec.priority, undefined, 'listener slot must not override job-list')
assert.deepEqual(Object.keys(slot.spec.inject()).sort(), ['hooks', 'killJob'])
assert.deepEqual(slot.spec.inject().hooks, { jobs: ctx.jobs.state })
const listeners = [
  { id: 'serve-1', kind: 'serve', label: 'tba sub', status: 'running', startedAt: 1000 },
  { id: 'serve-2', kind: 'serve', label: 'tba sub', status: 'stopping', startedAt: 2000 },
]
const observed = {}
const useJobs = selector => selector({ rows: { s1: [{ id: 'job-9', kind: 'pwsh', label: 'NORMAL-JOB-SHOULD-NOT-APPEAR', status: 'running', startedAt: 1 }] }, observed })
const t = (key, vars) => {
  const dict = { 'count.listeners.one': '{count} 个后台监听', 'count.listeners.other': '{count} 个后台监听', 'list.aria': '后台监听', 'section.listeners': '后台监听', 'status.running': '运行中', 'status.stopping': '停止中', 'duration.title.live': '已运行 {duration}', 'kill.stop': '停止 {label}', 'kill.confirm': '再按一次确认停止', 'kill.confirmAction': '确认停止', 'kill.failed': '停止失败，点此重试', 'kill.failed.action': '重试停止', 'kill.pending': '正在停止', 'kill.action': '停止', 'output.empty': '暂无输出' }
  const v = dict[key] || key
  return vars ? v.replace(/\{(\w+)\}/g, (_, n) => vars[n] == null ? '' : String(vars[n])) : v
}
hookIndex = 0; stateQueue = [true, undefined, null, Date.now(), { top: 12, left: 24 }, listeners]; effects = []
const tree = slot.component({ useJobs, killJob: slot.spec.inject().killJob, t })
function all(node, out = []) {
  if (node == null || typeof node !== 'object') return out
  out.push(node)
  for (const c of (node.children || [])) all(c, out)
  if (node.node) all(node.node, out)
  return out
}
const nodes = all(tree)
const texts = nodes.map(n => typeof n.children?.[0] === 'string' ? n.children[0] : null).filter(Boolean)
assert.ok(texts.includes('2 个后台监听'), 'listener-only count missing: ' + JSON.stringify(texts.slice(0, 20)))
assert.ok(!texts.some(x => x.includes('后台任务')), 'job count leaked into listener button/menu')
assert.ok(!JSON.stringify(tree).includes('NORMAL-JOB-SHOULD-NOT-APPEAR'), 'normal job leaked into listener menu')
assert.ok(nodes.some(n => n.portal === true && n.container === document.body), 'menu not portaled to body')
const killFace = slot.spec.inject().killJob
assert.equal(await killFace({ id: 'job-9', kind: 'pwsh' }), false, 'non-serve job must not use HTTP kill')
assert.equal(fetchCalls.length, 0)
assert.equal(await killFace({ id: 'serve-1', kind: 'serve' }), true)
assert.equal(fetchCalls[0].url, '/tba-serve/kill')
assert.deepEqual(JSON.parse(fetchCalls[0].init.body), { job_id: 'serve-1' })
// The polling source effect fetches only the listener registry.
const stopFetch = effects[0]()
await new Promise(r => setTimeout(r, 10))
assert.equal(fetchCalls[1].url, '/tba-serve/listeners')
stopFetch()
console.log('CLIENT_LISTENER_SEPARATE_OK', JSON.stringify({ id: slot.spec.id, order: slot.spec.order, texts: texts.slice(0, 8), fetches: fetchCalls.map(c => c.url) }))
})().catch(e => { console.error(e); process.exit(1) })