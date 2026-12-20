(async () => {
const fs = require('fs')
const path = require('path')
const file = path.resolve('dsh-tba-preset/client.js')
const source = fs.readFileSync(file, 'utf8')
const requireCalls = []
let captured
const effects = []
let hookIndex = 0
let stateQueue = []
const stateLog = []
const styleNodes = []
const listeners = []
const document = {
  body: { kind: 'body' },
  head: {
    children: styleNodes,
    appendChild(node) { styleNodes.push(node); return node },
  },
  createElement(tag) {
    return {
      tag,
      attributes: {},
      textContent: '',
      setAttribute(name, value) { this.attributes[name] = value },
      remove() {
        const index = styleNodes.indexOf(this)
        if (index >= 0) styleNodes.splice(index, 1)
      },
    }
  },
  addEventListener(type, fn) { listeners.push([type, fn]) },
  removeEventListener(type, fn) {
    const i = listeners.findIndex(([t, f]) => t === type && f === fn)
    if (i >= 0) listeners.splice(i, 1)
  },
}
global.window = {
  __ModuleLoader__: { load(mod) { captured = mod } },
  innerWidth: 1440,
  innerHeight: 900,
}
global.document = document
global.queueMicrotask = fn => Promise.resolve().then(fn)
const React = {
  createElement(type, props, ...children) { return { type, props: props || {}, children } },
  useEffect(fn) { effects.push(fn); return fn },
  useMemo(fn) { return fn() },
  useRef(value) { return { current: value } },
  useState(initial) {
    const value = stateQueue[hookIndex] !== undefined ? stateQueue[hookIndex] : initial
    stateLog.push({ index: hookIndex, initial, value })
    hookIndex += 1
    return [value, () => {}]
  },
}
const ReactDOM = {
  createPortal(node, container) { return { portal: true, node, container } },
}
function requireStub(name) {
  requireCalls.push(name)
  if (name === 'react') return React
  if (name === 'react-dom') return ReactDOM
  throw new Error('unexpected require: ' + name)
}
new Function('window', 'document', 'require', source)(global.window, global.document, requireStub)
if (!captured || captured.id !== '@local/dsh-tba-preset') throw new Error('module id mismatch')
const plugin = captured.factory(requireStub)
const effectCleanups = []
let localeInfo
let slotInfo
let slotComponent
let injectFace
const ctx = {
  effect(fn) { const c = fn(); if (typeof c === 'function') effectCleanups.push(c); return c },
  locale: {
    register(ns, dicts) { localeInfo = { ns, dicts }; return () => {} },
  },
  slots: {
    inject(name, factory) {
      slotInfo = { name }
      return factory()
    },
    register(spec, component) {
      slotInfo.spec = spec
      slotComponent = component
      injectFace = spec.inject()
      return { spec, component }
    },
  },
  jobs: {
    state: { marker: 'jobs-state' },
    watchRows() { return () => {} },
    observe() { return () => {} },
    kill() { return Promise.resolve({ ok: true }) },
  },
}
const applied = plugin.apply(ctx)
const slots = {
  name: slotInfo.name,
  id: slotInfo.spec.id,
  order: slotInfo.spec.order,
  locale: slotInfo.spec.locale,
}
const faceKeys = Object.keys(injectFace).sort()
const killOk = await injectFace.killJob('s1', 'j1')
const localeKeys = Object.keys(localeInfo.dicts.zh)
const style = styleNodes[0]
const styleInfo = style ? {
  count: styleNodes.length,
  attr: style.attributes['data-tba-job-split'],
  hasContainer: style.textContent.includes('@container (max-width: 460px)'),
  hasMedia: style.textContent.includes('@media (max-width: 900px)'),
  hasFull: style.textContent.includes('.tba-job-split-full'),
  hasCompact: style.textContent.includes('.tba-job-split-compact'),
} : null
const jobs = [
  { id: 'j1', label: 'task one', kind: 'pwsh', status: 'running', output: { total: 3 } },
  { id: 'j2', label: 'tba sub listener', kind: 'pwsh', status: 'running' },
]
const observed = {
  j1: { text: 'hello', gapBefore: 1, error: 'stream closed' },
}
const useJobs = selector => selector({ rows: { s1: jobs }, observed })
const t = (key, vars) => {
  const value = localeInfo.dicts.zh[key] || key
  return vars ? value.replace(/\{(\w+)\}/g, (_, name) => vars[name] == null ? '' : String(vars[name])) : value
}
function renderWith(states) {
  hookIndex = 0
  stateQueue = states
  effects.length = 0
  const tree = slotComponent({ sessionId: 's1', useJobs, watchRows: ctx.jobs.watchRows, observe: ctx.jobs.observe, killJob: ctx.jobs.kill, t })
  function renderNode(node) {
    if (node == null || typeof node !== 'object') return node
    if (Array.isArray(node)) return node.map(renderNode)
    if (typeof node.type === 'function') {
      const child = node.type(node.props)
      return { original: node, rendered: renderNode(child) }
    }
    if (node.node) return { ...node, node: renderNode(node.node), children: [] }
    return { ...node, children: (node.children || []).map(renderNode) }
  }
  return { tree, rendered: renderNode(tree), effects: effects.slice() }
}
stateLog.length = 0
const openRender = renderWith([true, 'j1', { key: 'j1', state: 'failed' }, { top: 12, left: 24 }])
const button = openRender.tree.children[0]
const spans = button.children.map(child => ({ className: child.props.className, title: child.props.title, aria: child.props['aria-label'], ariaHidden: child.props['aria-hidden'], text: child.children[0] }))
const portal = openRender.tree.children[1]
const menu = portal.node
function findAll(node, predicate, out = []) {
  if (node == null || typeof node !== 'object') return out
  if (predicate(node)) out.push(node)
  const candidates = []
  if (node.children) candidates.push(...node.children)
  if (node.node) candidates.push(node.node)
  if (node.original) candidates.push(node.original, node.rendered)
  if (node.props && node.props.children) candidates.push(node.props.children)
  for (const child of candidates) {
    if (Array.isArray(child)) { for (const item of child) findAll(item, predicate, out) }
    else findAll(child, predicate, out)
  }
  return out
}
const stopButton = findAll(portal.node, n => n.props && typeof n.props.title === 'string' && n.props.title.includes('停止失败'))[0]
const noticeCandidates = findAll(openRender.rendered, n => n.props && n.props.style && n.props.style.fontSize === '11px').map(n => n.children[0])
const panelNodes = findAll(openRender.rendered, n => n.props && n.props.style && n.props.style.fontFamily === 'monospace')
const noticeNodes = findAll(openRender.rendered, n => n.props && n.props.style && n.props.style.fontSize === '11px' && typeof n.children[0] === 'string' && (n.children[0].includes('丢弃') || n.children[0].includes('中断')))
const summary = {
  id: captured.id,
  inject: plugin.inject,
  requireCalls,
  slots,
  faceKeys,
  hooks: injectFace.hooks,
  killOk,
  locale: { ns: localeInfo.ns, languages: Object.keys(localeInfo.dicts), hasGap: localeKeys.includes('output.gap'), hasError: localeKeys.includes('output.error'), hasKillFailed: localeKeys.includes('kill.failed'), zhKillFailed: localeInfo.dicts.zh['kill.failed'], enKillFailed: localeInfo.dicts.en['kill.failed'] },
  style: styleInfo,
  trigger: { aria: button.props['aria-label'], title: button.props.title, hasArrowDown: typeof button.props.onKeyDown === 'function', hasClick: typeof button.props.onClick === 'function', spans },
  portal: { isPortal: portal.portal, targetBody: portal.container === document.body, role: menu.props.role, position: menu.props.style.position, top: menu.props.style.top, left: menu.props.style.left, background: menu.props.style.background, boxShadow: menu.props.style.boxShadow },
  killFailedTitle: stopButton.props.title,
  killFailedAria: stopButton.props['aria-label'],
  stateLog,
  portalShape: (function shape(n) {
    if (n == null) return null
    if (typeof n !== 'object') return typeof n === 'string' ? n.slice(0, 14) : String(n)
    if (Array.isArray(n)) return n.map(shape)
    if (typeof n.type === 'function') return 'component:' + (n.type.name || 'anon')
    if (n.type) return { type: n.type, children: (n.children || []).map(shape) }
    return { keys: Object.keys(n) }
  })(portal.node),
  noticeCount: noticeNodes.length,
  noticeCandidates,
  panelCount: panelNodes.length,
  noticeTexts: noticeNodes.map(n => n.children[0]),
  listenersAfterOpen: listeners.map(([type]) => type),
  applyReturn: applied,
  effectCleanupCount: effectCleanups.length,
}
for (const cleanup of effectCleanups) cleanup()
summary.styleAfterCleanup = styleNodes.length
console.log(JSON.stringify(summary, null, 2))
})().catch(error => { console.error(error); process.exit(1) })
