const fs = require('fs')
const assert = require('assert')
const file = 'D:\\dev\\mcp\\dsh-tba-preset\\client.js'
const source = fs.readFileSync(file, 'utf8')

let moduleDef
let hookIndex = 0
const states = []
const refs = []
const React = {
  createElement(type, props, ...children) {
    return { type, props: props || {}, children }
  },
  useState(init) {
    const i = hookIndex++
    if (!(i in states)) states[i] = typeof init === 'function' ? init() : init
    return [states[i], value => {
      states[i] = typeof value === 'function' ? value(states[i]) : value
    }]
  },
  useMemo(fn) { return fn() },
  useEffect() {},
  useRef(init) {
    const i = hookIndex++
    if (!(i in refs)) refs[i] = { current: init }
    return refs[i]
  },
}
const requireStub = id => {
  if (id === 'react') return React
  if (id === 'react-dom') {
    return { createPortal: (children, container) => ({ type: 'portal', props: { children, container }, children }) }
  }
  throw new Error('unexpected require: ' + id)
}
const documentStub = {
  body: {},
  head: { appendChild() {} },
  createElement: () => ({ setAttribute() {}, remove() {} }),
  addEventListener() {},
  removeEventListener() {},
}
const windowStub = { __ModuleLoader__: { load(def) { moduleDef = def } } }
new Function('window', 'require', 'document', source)(windowStub, requireStub, documentStub)
assert.ok(moduleDef, 'module definition loaded')
const preset = moduleDef.factory(requireStub)

const dictionaries = {}
let Component
const ctx = {
  effect(fn) { fn() },
  locale: { register(ns, dict) { dictionaries[ns] = dict } },
  slots: {
    inject(name, factory) { factory() },
    register(config, component) { Component = component },
  },
  jobs: { state: {}, watchRows() {}, observe() {}, kill() {} },
}
preset.apply(ctx)
assert.strict.equal(typeof Component, 'function', 'slot component registered')
const zh = dictionaries.tbaJobSplit && dictionaries.tbaJobSplit.zh
const en = dictionaries.tbaJobSplit && dictionaries.tbaJobSplit.en
for (const locale of [zh, en]) {
  for (const key of ['duration.s', 'duration.ms', 'duration.hm', 'duration.title.live', 'duration.title.done']) {
    assert.ok(locale && locale[key], 'locale key missing: ' + key)
  }
}

const rows = [
  { id: 'r1', kind: 'pwsh', label: 'tba sub listener', status: 'running', startedAt: 934000, progress: 'waiting' },
  { id: 'r2', kind: 'bash', label: 'build', status: 'completed', startedAt: 900000, finishedAt: 912345, output: { total: 1 } },
  { id: 'r3', kind: 'serve', label: 'server', status: 'failed', startedAt: 800000, finishedAt: 805000 },
]
hookIndex = 0
states[0] = true
states[1] = undefined
states[2] = null
states[3] = 1000000
states[4] = { top: 0, left: 0 }
const translate = (key, vars = {}) => {
  const template = zh[key] || key
  return template.replace(/\{([^}]+)\}/g, (_, name) => String(vars[name] ?? ''))
}
const tree = Component({
  sessionId: 'session',
  useJobs: selector => selector({ rows: { session: rows }, observed: {} }),
  watchRows() {},
  observe() {},
  killJob: async () => true,
  t: translate,
})

const nodes = []
const walk = node => {
  if (Array.isArray(node)) { node.forEach(walk); return }
  if (!node || typeof node !== 'object') return
  nodes.push(node)
  walk(node.children)
}
walk(tree)
const menu = nodes.find(node => node.props.role === 'menu')
assert.ok(menu, 'menu rendered')
assert.strict.equal(menu.props.style.background, 'var(--dsw-alias-bg-layer-2)')
assert.strict.equal(menu.props.style.border, '1px solid var(--dsw-alias-border-l2)')
assert.strict.equal(menu.props.style.color, 'var(--dsw-alias-label-primary)')
assert.strict.equal(menu.props.style.boxShadow, 'var(--dsw-elevation-prominent)')

const svg = nodes.find(node => node.type === 'svg')
assert.ok(svg, 'trigger SVG rendered')
assert.strict.equal(svg.props.style.color, 'var(--dsw-alias-label-tertiary)')
assert.ok(svg.children.filter(child => child.type === 'rect').length >= 2, 'two-layer SVG icon')

const dots = nodes.filter(node => node.type === 'span' && node.props.style && node.props.style.width === '8px')
assert.deepStrictEqual(dots.map(node => node.props.style.background), [
  'var(--dsw-alias-state-business-primary)',
  'var(--dsw-alias-state-error-primary)',
  'var(--dsw-alias-state-done-primary)',
])
assert.ok(dots.every(node => node.props.style.flex === '0 0 auto'), 'dots are flex:none')

const durations = nodes.filter(node => node.type === 'span' && node.props.style && node.props.style.fontVariantNumeric === 'tabular-nums')
assert.deepStrictEqual(durations.map(node => node.children[0]), ['1 分 6 秒', '5 秒', '12 秒'])
assert.strict.equal(durations[0].props.title, '已运行 1 分 6 秒')
assert.strict.equal(durations[2].props['aria-label'], '用时 12 秒')
assert.ok(durations.every(node => node.props.style.color === 'var(--dsw-alias-label-tertiary)'))

console.log('FACTORY_STUB_OK menu-bg=' + menu.props.style.background + ' dots=' + dots.length + ' durations=' + durations.length + ' svg=1')
