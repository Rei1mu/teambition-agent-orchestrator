import test from 'node:test'
import assert from 'node:assert/strict'
import {
  capFinalAnswer,
  compactBrief,
  createSubagentFinalRecorder,
  isSubagentSession,
  subagentReportArgs,
} from './index.js'

const subSession = (id = 'child-1', name = 'a2') => ({ id, name, header: { origin: 'subagent' } })
const assistant = (text) => ({ type: 'assistant/message', data: { message: { content: [{ type: 'text', text }] } } })
const completed = () => ({ type: 'turn/end', data: { reason: { kind: 'completed' } } })

function harness() {
  const calls = []
  const diag = []
  const recorder = createSubagentFinalRecorder({
    spawnFn: (cmd, args, opts) => {
      calls.push({ cmd, args, opts })
      return { on() {}, unref() {} }
    },
    diag: (row) => diag.push(row),
  })
  return { calls, diag, recorder }
}

test('compactBrief omits empty skill line, keeps body and all capability bullets', () => {
  const full = '===== 给子代理的任务简报（自包含，直接贴给 subagent）=====\n\n## 子任务：a1\ntask_id: task-1\n\n## 任务正文\n做点事\n\n# 项目: p1\n已启用 skill: 无\n\n## 你的职责（短协议）\n细节\n'
  const brief = compactBrief(full)
  assert.ok(!brief.includes('已启用 skill'), 'empty skill line must be dropped')
  assert.ok(brief.startsWith('做点事\n\n- shot'), 'body leads, bullets follow')
  for (const name of ['shot', 'git-main', 'release', 'gui-notes', 'no-console', 'git-create', 'cap-author', 'dsh-plugin', 'context-cost', 'dsh-listener']) {
    assert.ok(brief.split('\n').some((line) => line.startsWith('- ' + name + '  ')), 'missing capability bullet: ' + name)
  }
  assert.ok(brief.includes('做点事'), 'task body must be injected')
  assert.ok(!brief.includes('## 任务正文'), 'known heading must be dropped')
  assert.ok(!brief.includes('## 通用能力'), 'known heading must be dropped')
  assert.ok(!brief.includes('task_id: task-1'), 'task_id boilerplate must be dropped')
  assert.ok(!brief.includes('# 项目: p1'), 'project boilerplate must be dropped')
  assert.ok(!brief.includes('## 你的职责'), 'duty boilerplate must be dropped')
  assert.ok(!compactBrief('').includes('已启用 skill'))
  const withSkills = full.replace('已启用 skill: 无', '已启用 skill (1): modsearch\n按需读一个（不要全读）: `tba skill modsearch --project p1`')
  assert.ok(compactBrief(withSkills).startsWith('做点事\n\n已启用 skill (1): modsearch\n\n- shot'), 'body then skill then bullets')
})

test('capFinalAnswer collapses whitespace and caps at 119 characters', () => {
  assert.equal(capFinalAnswer('  Updated\n  protocol  '), 'Updated protocol')
  assert.equal(capFinalAnswer('x'.repeat(200)).length, 119)
  assert.equal(capFinalAnswer(undefined), '')
})

test('subagentReportArgs uses tba ask --done --text, not lead report', () => {
  assert.deepEqual(
    subagentReportArgs('task-2', 'OK Done'),
    ['ask', 'task-2', '--done', '--text', 'OK Done'],
  )
})

test('isSubagentSession checks origin and delegation depth', () => {
  assert.equal(isSubagentSession({ header: { origin: 'subagent' } }), true)
  assert.equal(isSubagentSession({ header: { delegationDepth: 1 } }), true)
  assert.equal(isSubagentSession({ header: {} }), false)
})

test('completed subagent turn writes final answer back to its task', () => {
  const { calls, diag, recorder } = harness()
  recorder.remember(['child-1', 'a2'], 'task-2', 'a2')
  const session = subSession()

  assert.equal(recorder.onSessionEvent(session, assistant('First draft')), false)
  assert.equal(calls.length, 0, 'draft assistant messages must not write back')

  assert.equal(recorder.onSessionEvent(session, assistant('OK Protocol updated')), false)
  assert.equal(recorder.onSessionEvent(session, completed()), true)
  assert.equal(calls.length, 1)
  assert.equal(calls[0].cmd, 'tba')
  assert.deepEqual(calls[0].args, ['ask', 'task-2', '--done', '--text', 'OK Protocol updated'])
  assert.equal(calls[0].opts.windowsHide, true)
  assert.equal(calls[0].opts.detached, true)
  assert.equal(calls[0].opts.env.DSH_SESSION_ID, 'child-1')
  assert.ok(diag.some((r) => r.phase === 'final-answer-written'))

  assert.equal(recorder.onSessionEvent(session, completed()), false, 'duplicate turn/end is idempotent')
  assert.equal(calls.length, 1)
})

test('root sessions and non-completed turns are ignored', () => {
  const { calls, recorder } = harness()
  recorder.remember(['root-1'], 'lead-task', 'lead')
  const root = { id: 'root-1', header: {} }
  recorder.onSessionEvent(root, assistant('lead answer'))
  recorder.onSessionEvent(root, completed())
  assert.equal(calls.length, 0)

  const session = subSession('child-2', 'a3')
  recorder.remember(['child-2'], 'task-3', 'a3')
  recorder.onSessionEvent(session, assistant('still working'))
  recorder.onSessionEvent(session, { type: 'turn/end', data: { reason: { kind: 'cancelled' } } })
  assert.equal(calls.length, 0)
})

test('long final answers are truncated before write-back', () => {
  const { calls, recorder } = harness()
  recorder.remember(['child-3'], 'task-4', 'a4')
  const session = subSession('child-3', 'a4')
  recorder.onSessionEvent(session, assistant('x'.repeat(500)))
  recorder.onSessionEvent(session, completed())
  assert.equal(calls[0].args[4].length, 119)
})
