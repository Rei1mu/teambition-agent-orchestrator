import assert from 'node:assert/strict'
import { apply } from '../dsh-tba-bridge/index.js'

class FakeAgent {
  constructor(id) {
    this.id = id
    this.calls = []
    this.inbox = { remove: (messageId) => this.calls.push(['remove', messageId]) }
  }
  send(message) { this.calls.push(['send', message]) }
  followup(message) { this.calls.push(['followup', message]) }
  steer(message) { this.calls.push(['steer', message]) }
  inject(message) { this.calls.push(['inject', message]) }
}

const agent = new FakeAgent('session-test')
const handlers = new Map()
apply({
  logger: { info() {}, warn() {}, error() {} },
  agents: { list: () => [agent], get: () => undefined },
  on(name, handler) { handlers.set(name, handler); return () => {} },
  effect() {}, // 不触发 Web 路由注册
})

const notice = (kind, form, summary) => ({
  id: 'm-' + Math.random().toString(16).slice(2),
  role: 'user',
  source: { kind, form, summary },
  content: [{ type: 'text', text: summary }],
})
const serve = notice('tool-jobs', 'notice', 'serve tba sub [status: completed]')
const normal = notice('tool-jobs', 'notice', 'background tba sub worker [status: completed]')
const other = notice('tool-jobs', 'notice', 'background build [status: completed]')
const legacy = notice('tba-tool-serve', 'notice', 'serve job finished')
const nonNotice = notice('tool-jobs', 'result', 'serve tba sub [status: completed]')

for (const method of ['send', 'followup', 'steer', 'inject']) {
  agent.calls.length = 0
  agent[method](serve)
  assert.equal(agent.calls.length, 0, method + ': serve tba sub notice must be silenced')
  agent[method](legacy)
  assert.equal(agent.calls.length, 0, method + ': legacy tba-tool-serve notice must stay silenced')
  agent[method](normal)
  assert.equal(agent.calls.length, 1, method + ': normal completion must be delivered')
  agent.calls.length = 0
  agent[method](other)
  assert.equal(agent.calls.length, 1, method + ': other completion must be delivered')
  agent.calls.length = 0
  agent[method](nonNotice)
  assert.equal(agent.calls.length, 1, method + ': non-notice message must be delivered')
}

const inboxHandler = handlers.get('agent/inbox/inserted')
assert.equal(typeof inboxHandler, 'function', 'inbox fallback handler must be installed')
agent.calls.length = 0
inboxHandler({ agent, message: serve })
assert.deepEqual(agent.calls, [['remove', serve.id]], 'inbox fallback must remove serve notice')
agent.calls.length = 0
inboxHandler({ agent, message: normal })
assert.deepEqual(agent.calls, [], 'inbox fallback must keep normal completion')

console.log('PASS: tba sub tool-jobs notice silenced; normal completion delivered')
