// bridge 派活注入：自包含简报要压成 task_id / tag / 任务正文 / 一行指路。
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { compactBrief } from '../dsh-tba-bridge/index.js'

const full = [
  '===== 给子代理的任务简报（自包含，直接贴给 subagent）=====',
  '',
  '## 子任务：a3: 精简 bridge 注入子智能体的消息',
  '',
  'task_id:  task-xyz',
  '项目:    p-test',
  '',
  'lead: 任务状态：lead start/sub 自动建为进行中；普通 ask -q 进待回复。',
  '',
  '## 任务正文',
  '只改 bridge 代码，写单测。',
  '',
  '# 项目: p-test',
  '项目 ID: p-test',
  '已启用 skill: 无',
  '通用能力，用到才读正文',
  '- shot 看界面/验收 UI',
  '- git-main 要提交推送',
  '- cap-author 要给 tba 加/改通用能力',
  '能力项清单：' + 'x'.repeat(1200),
  '',
  '## 你的职责（短协议）',
  '0. 本任务 tag a3 与 task_id 已写在简报头。',
  '7. 结论首行写 OK ... 或 FAIL ...',
  '',
  '主代理：派活一步到位，跑 tba task sub --tag aN（bridge 自动激活 subagent）。',
].join('\n')

const slim = compactBrief(full)
assert.ok(full.length > 1000, '样本得够大才比得出差异')
assert.ok(slim.length < 200, '注入消息必须明显变小: ' + slim.length)
assert.ok(slim.length * 5 < full.length, '至少压到原来的 1/5')
assert.ok(slim.includes('task_id: task-xyz'), '保留 task_id')
assert.ok(slim.includes('tag: a3'), '保留 tag')
assert.ok(slim.includes('只改 bridge 代码，写单测。'), '保留任务正文')
assert.ok(slim.includes('AGENTS.md') && slim.includes('tba cap list'), '保留一行指路')
for (const dropped of ['## 你的职责', '通用能力', 'git-main', 'lead: 任务状态', '主代理：派活']) {
  assert.ok(!slim.includes(dropped), '不该再注入: ' + dropped)
}
assert.equal(compactBrief(full.replace(/\n/g, '\r\n')), slim, 'CRLF 简报同样精简')

// 老式/自定义短简报没有「## 任务正文」标记，原样注入，不改契约。
assert.equal(compactBrief('OK 子任务简报\n第一步：读代码'), 'OK 子任务简报\n第一步：读代码')
assert.equal(compactBrief(''), '')

// 注入路径验证：dispatch 给 startActivation / sendMessage 的 prompt 就是精简后的文本。
const root = mkdtempSync(join(tmpdir(), 'bridge-compact-brief-'))
process.env.TBA_DATA_DIR = root
process.env.TBA_BRIDGE_TOKEN = 'test-token'
mkdirSync(join(root, 'briefs'), { recursive: true })
writeFileSync(join(root, 'briefs', 'task-xyz.md'), full, 'utf8')

const routes = []
const starts = []
const sends = []
const parent = {
  id: 's-lead',
  session: { id: 's-lead', header: { origin: 'root', delegationDepth: 0 } },
}
const subagents = {
  getProvider(name) { return name === 'spawn' ? { name: 'spawn' } : undefined },
  async listDescendants() { return [] },
  async sendMessage(sender, targetId, content) { sends.push(content); return 'msg-' + sends.length },
  async startActivation(spec) { starts.push(spec); return { childId: 'child-xyz', name: spec.name } },
}
const services = {
  agents: { get: (id) => id === parent.id ? parent : undefined, list: () => [parent] },
  subagents,
  webServer: { register(spec) { routes.push(spec); return () => {} } },
}
const ctx = {
  logger: { info() {}, warn() {} },
  on() {},
  interval() {},
  effect(fn) { fn() },
  get(name) { return services[name] },
}
const { apply } = await import('../dsh-tba-bridge/index.js')
apply(ctx, {})
const dispatch = routes.find((r) => r.path === '/tba-bridge/dispatch')
assert.ok(dispatch, '/tba-bridge/dispatch 路由必须在')

const req = (payload) => ({
  method: 'POST',
  socket: { remoteAddress: '127.0.0.1' },
  headers: { 'content-type': 'application/json', 'x-tba-bridge-token': 'test-token' },
  async *[Symbol.asyncIterator]() { yield Buffer.from(JSON.stringify(payload), 'utf8') },
})
const res = () => ({
  statusCode: 0, headers: {}, body: '',
  setHeader(k, v) { this.headers[k.toLowerCase()] = v },
  end(chunk) { this.body = chunk ?? ''; return this },
})

const first = res()
await dispatch.handler(req({ sessionId: parent.id, tag: 'a3', taskId: 'task-xyz', title: '精简注入' }), first)
assert.equal(first.statusCode, 200, first.body)
assert.equal(starts.length, 1)
assert.deepEqual(starts[0].prompt, [{ type: 'text', text: slim }], '新建子代理注入精简简报')
// --title 只进 label（首次激活定名），不进注入 prompt；不是消息过大的来源。
assert.equal(starts[0].label, '精简注入')
assert.ok(!starts[0].prompt[0].text.includes('精简注入'))

rmSync(root, { recursive: true, force: true })
console.log('BRIDGE_COMPACT_BRIEF_OK')
