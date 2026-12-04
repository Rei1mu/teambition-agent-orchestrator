import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import {
  allowWakeFallback,
  autoBindLeadForSession,
  autoCompactDue,
  capFinalAnswer,
  compactBrief,
  composeLeadUsageNote,
  convertDshImages,
  createSubagentFinalRecorder,
  isSubagentSession,
  isTbaModeSession,
  leadSessionTitle,
  leadLabelForSession,
  leadRootsFromConfig,
  lastUsageLine,
  leadUsageLabel,
  normalizeLeadUsageNote,
  parseSmsg,
  placeLeadSession,
  platformFromBotId,
  modelSelectionFromEvents,
  projectedPressureSnapshot,
  resolveLeadAgentOptions,
  resolveLeadPreset,
  resolveLeadCwd,
  resolveWakeBrief,
  subagentWakePayload,
  tbaProjectBinding,
  bindLeadForNewSession,
  createDeliverOne,
  leadBindingForCwd,
  leadBindingsForCwd,
  parseLeadSubInstruction,
  resolveWakeSessionIds,
  wakeSessionIds,
} from './index.js'

const subSession = (id = 'child-1', name = 'a2') => ({ id, name, header: { origin: 'subagent' } })
const assistant = (text) => ({ type: 'assistant/message', data: { message: { content: [{ type: 'text', text }] } } })
const completed = () => ({ type: 'turn/end', data: { reason: { kind: 'completed' } } })

function harness(usageLineFor = () => '', rootSessionFor = () => 'root-1') {
  const payloads = []
  const diag = []
  const recorder = createSubagentFinalRecorder({
    wakeFn: async (payload) => { payloads.push(payload); return true },
    diag: (row) => diag.push(row),
    usageLineFor,
    rootSessionFor,
  })
  return { payloads, diag, recorder }
}

test('compactBrief keeps body only, drops skills and capability bullets', () => {
  const full = '===== 给子代理的任务简报（自包含，直接贴给 subagent）=====\n\n## 子任务：a1\ntask_id: task-1\n\n## 任务正文\n做点事\n\n# 项目: p1\n已启用 skill: 无\n\n## 你的职责（短协议）\n细节\n'
  const brief = compactBrief(full)
  assert.equal(brief, '做点事', 'body only; capability bullets stay in AGENTS.md')
  assert.ok(brief.includes('做点事'), 'task body must be injected')
  assert.ok(!brief.includes('## 任务正文'), 'known heading must be dropped')
  assert.ok(!brief.includes('## 通用能力'), 'known heading must be dropped')
  assert.ok(!brief.includes('task_id: task-1'), 'task_id boilerplate must be dropped')
  assert.ok(!brief.includes('# 项目: p1'), 'project boilerplate must be dropped')
  assert.ok(!brief.includes('## 你的职责'), 'duty boilerplate must be dropped')
  assert.ok(!compactBrief('').includes('已启用 skill'))
  const withSkills = full.replace('已启用 skill: 无', '已启用 skill (1): modsearch\n按需读一个（不要全读）: `tba skill modsearch --project p1`')
  assert.equal(compactBrief(withSkills), '做点事', 'skill status must not be injected')
})

test('compactBrief keeps mortis persona and history for chat subagents', () => {
  const full = '===== Koishi 聊天代理简报（自包含）=====\n代理名称: qq-1081241203\n\n## 任务正文\n[qq/group RR] nihao\n\n## 角色设定（mortis persona.lua system_prompt）\n你是 mortis。简洁准确。\n\n## 最近聊天记录\nuser: 你好\n\n## 你的职责（短协议）\n不该注入的规则\n'
  const brief = compactBrief(full)
  assert.ok(brief.includes('[qq/group RR] nihao'), 'chat body must be injected')
  assert.ok(brief.includes('## 角色设定'), 'persona heading must survive')
  assert.ok(brief.includes('你是 mortis。简洁准确。'), 'persona text must survive')
  assert.ok(brief.includes('## 最近聊天记录'), 'history must survive')
  assert.ok(!brief.includes('不该注入的规则'), 'duty boilerplate stays dropped')
})

test('leadUsageLabel keeps the lead prefix for numbered sessions', () => {
  assert.equal(leadUsageLabel(1), 'lead1')
  assert.equal(leadUsageLabel(12), 'lead12')
  assert.equal(leadUsageLabel(0), 'leadN')
  assert.equal(leadUsageLabel(undefined), 'leadN')
  assert.equal(allowWakeFallback({ strictSession: true }), false)
  assert.equal(allowWakeFallback({}), true)
  assert.deepEqual(leadRootsFromConfig({ leadRoots: ['D:\\dev', 'D:\\c1'] }), ['D:\\dev', 'D:\\c1'])
})

test('leadLabelForSession falls back to persistent memory binding', async () => {
  const original = globalThis.fetch
  globalThis.fetch = async () => ({
    ok: true,
    json: async () => ({ leadN: 1, session: 'lead-s-bound' }),
  })
  try {
    assert.equal(await leadLabelForSession('lead-s-bound'), 'lead1')
    assert.equal(await leadLabelForSession('other-session'), 'leadN')
  } finally {
    globalThis.fetch = original
  }
})

test('leadLabelForSession rejects MMKV binding that diverges from tasks.json', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'tba-lead-binding-'))
  const sid = 'lead-s-bound'
  mkdirSync(join(dir, 'lead-sessions'), { recursive: true })
  writeFileSync(join(dir, 'lead-sessions', sid + '.tasks.json'), JSON.stringify({ p1: 'task-current' }))
  const prevDir = process.env.TBA_DATA_DIR
  const prevFetch = globalThis.fetch
  process.env.TBA_DATA_DIR = dir
  globalThis.fetch = async () => ({
    ok: true,
    json: async () => ({ leadN: 3, session: sid, task_id: 'task-stale' }),
  })
  try {
    assert.equal(await leadLabelForSession(sid), 'leadN')
  } finally {
    globalThis.fetch = prevFetch
    if (prevDir === undefined) delete process.env.TBA_DATA_DIR
    else process.env.TBA_DATA_DIR = prevDir
    rmSync(dir, { recursive: true, force: true })
  }
})

test('composeLeadUsageNote mirrors lead task note body', () => {
  assert.equal(
    composeLeadUsageNote('  用户：x\n\nlead 回复  ', '  用量 1K tok ￥0.0000/0积分  '),
    '用户：x\n\nlead 回复\n用量 1K tok ￥0.0000/0积分',
  )
  assert.equal(composeLeadUsageNote('正文\n', ''), '正文')
  assert.equal(composeLeadUsageNote('', '用量 1K tok ￥0/0积分'), '用量 1K tok ￥0/0积分')
  assert.equal(
    normalizeLeadUsageNote('正文\nlead12 184K ￥0.0058/0.08', 'lead1'),
    '正文\nlead1 184K ￥0.0058/0.08',
  )
  assert.equal(normalizeLeadUsageNote('正文\nlead12 184K ￥0.0058/0.08', 'leadN'), '正文')
  assert.equal(lastUsageLine('正文\nlead12 184K ￥0.0058/0.08'), 'lead12 184K ￥0.0058/0.08')
  assert.equal(lastUsageLine('正文'), '')
})

test('capFinalAnswer collapses whitespace and caps at 119 characters', () => {
  assert.equal(capFinalAnswer('  Updated\n  protocol  '), 'Updated protocol')
  assert.equal(capFinalAnswer('x'.repeat(200)).length, 119)
  assert.equal(capFinalAnswer(undefined), '')
})

test('subagentWakePayload targets lead session and never uses tba ask', () => {
  const payload = subagentWakePayload({ taskId: 'task-2', tag: 'a2', leadSessionId: 'root-1' }, 'OK Done', '用量 3K tok')
  assert.equal(payload.kind, 'subagent-final')
  assert.equal(payload.strictSession, true)
  assert.equal(payload.sessionId, 'root-1')
  assert.equal(payload.taskId, 'task-2')
  assert.equal(payload.tag, 'a2')
  assert.equal(payload.role, 'subagent a2')
  assert.ok(payload.text.startsWith('[子代理完成] taskId=task-2 aN=a2\nOK Done'))
  assert.ok(payload.text.endsWith('\n用量 3K tok'))
  assert.ok(!JSON.stringify(payload).includes('--done'))
})

test('isSubagentSession checks origin and delegation depth', () => {
  assert.equal(isSubagentSession({ header: { origin: 'subagent' } }), true)
  assert.equal(isSubagentSession({ header: { delegationDepth: 1 } }), true)
  assert.equal(isSubagentSession({ header: {} }), false)
})

test('completed subagent wakes remembered root session, not its child id', async () => {
  const { payloads, diag, recorder } = harness()
  recorder.remember(['child-1', 'a2'], 'task-2', 'a2', 'root-1')
  const session = subSession()

  assert.equal(await recorder.onSessionEvent(session, assistant('First draft')), false)
  assert.equal(payloads.length, 0, 'draft assistant messages must not wake')

  assert.equal(await recorder.onSessionEvent(session, assistant('OK Protocol updated')), false)
  assert.equal(await recorder.onSessionEvent(session, completed()), true)
  assert.equal(payloads.length, 1)
  assert.equal(payloads[0].sessionId, 'root-1')
  assert.equal(payloads[0].taskId, 'task-2')
  assert.ok(payloads[0].text.includes('OK Protocol updated'))
  assert.ok(diag.some((r) => r.phase === 'final-answer-woken' && r.leadSessionId === 'root-1'))

  assert.equal(await recorder.onSessionEvent(session, completed()), false, 'duplicate turn/end is idempotent')
  assert.equal(payloads.length, 1)
})

test('completed subagent appends its own usage line to wake text', async () => {
  const usageLine = '用量 3K tok ￥0.0045/0.06积分'
  const lines = []
  const { payloads, recorder } = harness((sid) => {
    lines.push(sid)
    return sid === 'child-1' ? usageLine : '用量 1K tok ￥0.0000/0积分'
  })
  recorder.remember(['child-1'], 'task-2', 'a2', 'root-1')
  const session = subSession()
  await recorder.onSessionEvent(session, assistant('OK Done'))
  assert.equal(await recorder.onSessionEvent(session, completed()), true)
  assert.deepEqual(lines, ['child-1'], '用量按子会话 id 取，不复用 lead 快照')
  assert.ok(payloads[0].text.endsWith(usageLine))
})

test('two sessions reuse same aN without crossing final wake', async () => {
  const payloads = []
  const recorder = createSubagentFinalRecorder({
    wakeFn: async (payload) => { payloads.push(payload); return true },
    rootSessionFor: (session) => session?.header?.parentSession ?? '',
  })
  assert.equal(recorder.remember(['child-r1', 'a2'], 'task-r1', 'a2', 'root-1'), true)
  assert.equal(recorder.remember(['child-r2', 'a2'], 'task-r2', 'a2', 'root-2'), true)
  const child1 = { id: 'child-r1', name: 'a2', header: { origin: 'subagent', parentSession: 'root-1' } }
  const child2 = { id: 'child-r2', name: 'a2', header: { origin: 'subagent', parentSession: 'root-2' } }
  for (const child of [child1, child2]) {
    await recorder.onSessionEvent(child, assistant('OK Done'))
    assert.equal(await recorder.onSessionEvent(child, completed()), true)
  }
  assert.deepEqual(payloads.map((p) => [p.sessionId, p.taskId]), [
    ['root-1', 'task-r1'],
    ['root-2', 'task-r2'],
  ])
  assert.ok(payloads.every((p) => p.strictSession === true))
})

test('stale bare aN in final-map never wakes its old owner', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'tba-final-scope-'))
  const mapPath = join(dir, 'map.json')
  writeFileSync(mapPath, JSON.stringify({
    a2: { taskId: 'task-old', tag: 'a2', leadSessionId: 'root-old', source: '' },
  }))
  const payloads = []
  const recorder = createSubagentFinalRecorder({
    persistPath: mapPath,
    wakeFn: async (payload) => { payloads.push(payload); return true },
    rootSessionFor: () => 'root-new',
  })
  const child = subSession('child-new', 'a2')
  await recorder.onSessionEvent(child, assistant('OK Done'))
  assert.equal(await recorder.onSessionEvent(child, completed()), false)
  assert.equal(payloads.length, 0)
  rmSync(dir, { recursive: true, force: true })
})

test('convertDshImages rewrites DSH resource URIs to absolute pic markers', () => {
  const cwd = 'D:\\dev\\mcp'
  const uri = 'dsh-resource://file/session/s1/pic/a.png'
  assert.equal(convertDshImages(`看 ![pic](${uri})`, cwd), `看 [pic=${join(cwd, 'pic', 'a.png')}]`)
  assert.equal(
    convertDshImages('dsh-resource://file/absolute/C:/Users/user/tba/pic/b.jpg', cwd),
    '[pic=C:\\Users\\user\\tba\\pic\\b.jpg]',
  )
  assert.equal(convertDshImages('已有 [pic=D:\\x\\c.png]', cwd), '已有 [pic=D:\\x\\c.png]')
})

test('parseSmsg keeps from/botid/platform and media markers verbatim', () => {
  const msg = '看这个 [pic=C:\\Users\\user\\tba\\pic\\a1.jpg] 还有 [video=C:\\Users\\user\\tba\\pic\\clip] / [audio=C:\\Users\\user\\tba\\pic\\voice]'
  const parsed = parseSmsg('前言\n' + `smsg(group-1,qq:9001,${msg})` + '\n后记')
  assert.ok(parsed)
  assert.equal(parsed.from, 'group-1')
  assert.equal(parsed.botid, 'qq:9001')
  assert.equal(parsed.platform, 'qq')
  assert.equal(parsed.msg, msg)
  assert.equal(parsed.smsg, `smsg(group-1,qq:9001,${msg})`)
  assert.equal(platformFromBotId('telegram:42'), 'tg')
  assert.equal(parseSmsg('没有调用'), null)
  assert.equal(parseSmsg('smsg(a,b,)'), null)
})

test('explicit smsg goes to IM with full msg, not lead wake or last-line answer', async () => {
  const replies = []
  const recorder = createSubagentFinalRecorder({
    wakeFn: async () => { throw new Error('smsg must not wake lead') },
    replyFn: async (payload) => { replies.push(payload); return true },
  })
  recorder.remember(['qq-child'], 'task-9', 'qq-123456', 'root-1', 'mortis-chat')
  const session = subSession('qq-child', 'qq-123456')
  const msg = '你好 [video=C:\\Users\\user\\tba\\pic\\clip]'
  await recorder.onSessionEvent(session, assistant(`先写草稿，最后输出 smsg(group-1,qq:9001,${msg})`))
  await recorder.onSessionEvent(session, assistant('这句不能当答复'))
  assert.equal(await recorder.onSessionEvent(session, completed()), true)
  assert.equal(replies.length, 1)
  assert.equal(replies[0].taskId, 'task-9')
  assert.equal(replies[0].from, 'group-1')
  assert.equal(replies[0].botid, 'qq:9001')
  assert.equal(replies[0].platform, 'qq')
  assert.equal(replies[0].msg, msg)
  assert.equal(replies[0].text, msg)
  assert.ok(replies[0].smsg.startsWith('smsg(group-1,qq:9001,'))

  const mapDir = mkdtempSync(join(tmpdir(), 'tba-final-map-'))
  const mapPath = join(mapDir, 'map.json')
  createSubagentFinalRecorder({ persistPath: mapPath }).remember(['child-persist'], 'task-10', 'a3', 'root-2', '')
  const woke = []
  const recovered = createSubagentFinalRecorder({
    persistPath: mapPath,
    wakeFn: async (payload) => { woke.push(payload); return true },
  })
  const persistedSession = subSession('child-persist', 'child-persist')
  await recovered.onSessionEvent(persistedSession, assistant('最终结论'))
  assert.equal(await recovered.onSessionEvent(persistedSession, completed()), true)
  assert.equal(woke.length, 1)
  assert.equal(woke[0].sessionId, 'root-2')
  assert.ok(woke[0].text.includes('最终结论'))
  rmSync(mapDir, { recursive: true, force: true })
})

test('mortis-chat without smsg is skipped, not replied from last assistant line', async () => {
  const diag = []
  const replies = []
  const recorder = createSubagentFinalRecorder({
    diag: (row) => diag.push(row),
    replyFn: async (payload) => { replies.push(payload); return true },
  })
  recorder.remember(['qq-child-2'], 'task-10', 'qq-2', 'root-1', 'mortis-chat')
  const session = subSession('qq-child-2', 'qq-2')
  await recorder.onSessionEvent(session, assistant('最后一句不能回 IM'))
  assert.equal(await recorder.onSessionEvent(session, completed()), false)
  assert.equal(replies.length, 0)
  assert.ok(diag.some((row) => row.phase === 'smsg-missing'))
})

test('final answer never falls back to current root without task owner', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'tba-final-no-owner-'))
  const payloads = []
  const diag = []
  const recorder = createSubagentFinalRecorder({
    persistPath: join(dir, 'map.json'),
    wakeFn: async (payload) => { payloads.push(payload); return true },
    diag: (row) => diag.push(row),
    rootSessionFor: () => 'root-from-parent',
  })
  assert.equal(recorder.remember(['child-2'], 'task-3', 'a3', ''), false)
  const session = subSession('child-2', 'a3')
  await recorder.onSessionEvent(session, assistant('OK Done'))
  assert.equal(await recorder.onSessionEvent(session, completed()), false)
  assert.equal(payloads.length, 0)
  assert.ok(diag.some((row) => row.phase === 'final-answer-skip'))
  rmSync(dir, { recursive: true, force: true })
})

test('missing lead session skips final wake instead of targeting child id', async () => {
  const { payloads, diag, recorder } = harness(() => '', () => '')
  recorder.remember(['child-4'], 'task-5', 'a5')
  const session = subSession('child-4', 'a5')
  await recorder.onSessionEvent(session, assistant('OK Done'))
  assert.equal(await recorder.onSessionEvent(session, completed()), false)
  assert.equal(payloads.length, 0)
  assert.ok(diag.some((r) => r.phase === 'final-answer-no-lead'))
})

test('root sessions and non-completed turns are ignored', async () => {
  const { payloads, recorder } = harness()
  recorder.remember(['root-1'], 'lead-task', 'lead', 'root-1')
  const root = { id: 'root-1', header: {} }
  await recorder.onSessionEvent(root, assistant('lead answer'))
  await recorder.onSessionEvent(root, completed())
  assert.equal(payloads.length, 0)

  const session = subSession('child-3', 'a4')
  recorder.remember(['child-3'], 'task-4', 'a4', 'root-1')
  await recorder.onSessionEvent(session, assistant('still working'))
  await recorder.onSessionEvent(session, { type: 'turn/end', data: { reason: { kind: 'cancelled' } } })
  assert.equal(payloads.length, 0)
})

test('projectedPressureSnapshot and cooldown gate auto compact', () => {
  const dir = mkdtempSync(join(tmpdir(), 'tba-auto-compact-'))
  const sid = 'session-x'
  const file = join(dir, sid + '.json')
  writeFileSync(file, JSON.stringify({ record: { rows: { contextPressure: { val: {
    contextWindow: 1000, pressureTokens: 700, surfaceTokens: 900, sampledSurfaceTokens: 200,
  } } } } }))
  const snap = projectedPressureSnapshot(sid, dir)
  assert.equal(snap.projected, 1400)
  assert.equal(snap.ratio, 1.4)
  assert.equal(autoCompactDue(snap, 2), false, '冷却未满 3 轮不触发')
  assert.equal(autoCompactDue(snap, 3), true, '压力达标且冷却满 3 轮触发')
  writeFileSync(file, JSON.stringify({ record: { rows: { contextPressure: { val: {
    contextWindow: 960000, pressureTokens: 70000, surfaceTokens: 0, sampledSurfaceTokens: 0,
  } } } } }))
  assert.equal(autoCompactDue(projectedPressureSnapshot(sid, dir), 9), false, '低于 75% 不触发')
  rmSync(dir, { recursive: true, force: true })
})

test('resolveLeadCwd enforces allowlist and creates missing dirs', () => {
  const root = mkdtempSync(join(tmpdir(), 'lead-cwd-'))
  const target = join(root, 'a', 'b')
  const got = resolveLeadCwd(target, [root])
  assert.equal(got.toLowerCase(), resolve(target).toLowerCase())
  assert.ok(existsSync(target), 'missing cwd should be created')
  assert.throws(() => resolveLeadCwd(join(tmpdir(), 'outside-' + process.pid), [root]), /outside allowlist/)
  assert.throws(() => resolveLeadCwd(join(root, '..', 'escape'), [root]), /outside allowlist/)
  rmSync(root, { recursive: true, force: true })
})

test('long final answers are truncated before wake', async () => {
  const { payloads, recorder } = harness()
  recorder.remember(['child-5'], 'task-6', 'a6', 'root-1')
  const session = subSession('child-5', 'a6')
  await recorder.onSessionEvent(session, assistant('x'.repeat(500)))
  await recorder.onSessionEvent(session, completed())
  assert.equal(payloads[0].answer.length, 119)
})

test('modelSelectionFromEvents uses the latest recorded route', () => {
  const selection = modelSelectionFromEvents([
    { type: 'model/selection', data: { provider: 'magpie', model: 'group/free' } },
    { type: 'user/message', data: {} },
    { type: 'model/selection', data: { provider: 'dsh-mortis', model: 'dsh-mortis-agent--pool-expllg1j', reasoningEffort: 'low' } },
  ])
  assert.deepEqual(selection, { provider: 'dsh-mortis', model: 'dsh-mortis-agent--pool-expllg1j', reasoningEffort: 'low' })
})

test('resolveLeadAgentOptions prefers current DSH model over workspace history', async () => {
  const diag = []
  const ctx = {
    get: (name) => ({
      workspaceRegistry: { resolveByPath: async () => ({ sessionIds: ['old-1'] }) },
      sessions: { get: (id) => id === 'old-1' ? { id } : undefined },
      sessionProjections: { snapshot: () => ({ values: { modelSelection: { provider: 'magpie', model: 'group/free1' } } }) },
      agentDefaultModel: { currentSelection: () => ({ provider: 'magpie', model: 'group/free', reasoningEffort: 'low' }) },
    })[name],
  }
  const options = await resolveLeadAgentOptions(ctx, {}, 'D:\\dev\\mcp', (row) => diag.push(row))
  assert.deepEqual(options, { provider: 'magpie', model: 'group/free', reasoningEffort: 'low' })
  assert.equal(diag.at(-1).source, 'current')
})

test('resolveLeadAgentOptions inherits workspace session when current service is unavailable', async () => {
  const diag = []
  const ctx = {
    get: (name) => ({
      workspaceRegistry: { resolveByPath: async () => ({ sessionIds: ['old-1'] }) },
      sessions: { get: (id) => id === 'old-1' ? { id } : undefined },
      sessionProjections: { snapshot: () => ({ values: { modelSelection: { provider: 'magpie', model: 'group/free1' } } }) },
    })[name],
  }
  const options = await resolveLeadAgentOptions(ctx, {}, 'D:\\dev\\mcp', (row) => diag.push(row))
  assert.deepEqual(options, { provider: 'magpie', model: 'group/free1' })
  assert.equal(diag.at(-1).source, 'inherited')
})

test('resolveLeadAgentOptions falls back to configured default when services and history miss', async () => {
  const diag = []
  const ctx = { get: () => undefined }
  const options = await resolveLeadAgentOptions(ctx, { defaultAgentOptions: { provider: 'magpie', model: 'group/free', reasoningEffort: 'low' } }, 'D:\\dev\\mcp', (row) => diag.push(row))
  assert.deepEqual(options, { provider: 'magpie', model: 'group/free', reasoningEffort: 'low' })
  assert.equal(diag.at(-1).source, 'default')
})


test('leadSessionTitle uses project or cwd basename', () => {
  assert.equal(leadSessionTitle(1, 'tba-cli', 'D:\\dev\\mcp'), 'lead1 - tba-cli')
  assert.equal(leadSessionTitle(2, '', 'D:\\dev\\mcp'), 'lead2 - mcp')
})

test('placeLeadSession attaches to resolved workspace and names session', async () => {
  const diag = []
  const touches = []
  const ctx = {
    get: (name) => ({
      workspaceRegistry: {
        resolveByPath: async () => ({
          id: 'ws-1',
          attachSession: async (sid) => touches.push(['attach', sid]),
        }),
      },
      sessionTitle: { rename: (_session, title) => touches.push(['rename', title]) },
    })[name],
  }
  await placeLeadSession(ctx, { id: 'lead-sid' }, 'D:\\dev\\mcp', 'lead1 - tba-cli', (row) => diag.push(row))
  assert.deepEqual(touches, [['attach', 'lead-sid'], ['rename', 'lead1 - tba-cli']])
  assert.ok(diag.some((row) => row.phase === 'lead-session-attached'))
})


test('resolveLeadPreset defaults to tbaptc and mounts resolved preset', async () => {
  const mounted = []
  const ctx = {
    get: (name) => ({
      agentPresets: {
        resolve: async (id) => ({ id }),
        mount: async (_agentCtx, id) => mounted.push(id),
      },
    })[name],
  }
  const preset = await resolveLeadPreset(ctx)
  assert.equal(preset.agentPreset, 'tbaptc')
  await preset.setup({ marker: 'agent-ctx' })
  assert.deepEqual(mounted, ['tbaptc'])
})

test('tbaProjectBinding needs non-empty .tba/project and walks up', () => {
  const root = mkdtempSync(join(tmpdir(), 'tba-project-'))
  const child = join(root, 'sub')
  mkdirSync(join(root, '.tba'), { recursive: true })
  mkdirSync(child, { recursive: true })
  assert.equal(tbaProjectBinding(child), '')
  writeFileSync(join(root, '.tba', 'project'), '\n# comment\n')
  assert.equal(tbaProjectBinding(child), '')
  writeFileSync(join(root, '.tba', 'project'), '\n# comment\np-1\n')
  assert.equal(tbaProjectBinding(child), 'p-1')
  rmSync(root, { recursive: true, force: true })
})
test('isTbaModeSession only matches tba preset meta on root sessions', () => {
  assert.equal(isTbaModeSession({ header: { meta: { agentPreset: 'tbaptc' } } }), true)
  assert.equal(isTbaModeSession({ meta: { agentPreset: 'tbaptc' } }), true)
  assert.equal(isTbaModeSession({ meta: { agentPreset: 'other' } }), false)
  assert.equal(isTbaModeSession({ header: { origin: 'subagent', meta: { agentPreset: 'tbaptc' } } }), false)
  assert.equal(isTbaModeSession({}), false)
})

test('resolveWakeBrief falls back to payload text without mortis', () => {
  const brief = resolveWakeBrief({ text: 'fallback body', localId: 'task-9' }, false, 'a4', 'task-9', 'task-9')
  assert.ok(brief.includes('DISPATCH a4 task-9'))
  assert.ok(brief.includes('fallback body'))
})


test('leadBindingForCwd matches project and cwd case-insensitively', () => {
  const bindings = [
    { n: 1, session: 'old-1', cwd: 'D:\\dev\\mcp', project: 'mcp', task_id: 't-1' },
    { n: 2, session: 'old-2', cwd: 'D:\\dev\\koishi-mortis', project: 'mortis', task_id: 't-2' },
  ]
  assert.equal(leadBindingForCwd(bindings, 'd:/dev/MCP/', 'mcp')?.n, 1)
  assert.equal(leadBindingForCwd(bindings, 'D:\\dev\\koishi-mortis', 'other')?.n, 2)
  assert.equal(leadBindingForCwd(bindings, 'D:\\dev\\other', 'other'), null)
})

test('autoBindLeadForSession rebinds stale leadN session in current workspace', async () => {
  const calls = []
  const diag = []
  const session = { id: 'new-sid', header: { cwd: 'D:\\dev\\mcp', origin: 'root', delegationDepth: 0 } }
  const deps = {
    cwdOf: () => 'D:\\dev\\mcp',
    projectOf: () => 'mcp',
    available: async () => true,
    fetchBindings: async () => ({ bindings: [{ n: 1, session: 'old-sid', cwd: 'D:\\dev\\mcp', project: 'mcp', task_id: 't-1' }] }),
    bind: async (...args) => { calls.push(args) },
    diag: (row) => diag.push(row),
  }
  assert.equal(await autoBindLeadForSession(session, { agents: { get: () => undefined } }, deps), true)
  assert.deepEqual(calls, [[1, 'new-sid', 'D:\\dev\\mcp', 'mcp', 't-1']])
  assert.equal(diag.at(-1).phase, 'lead-session-auto-bound')
})

test('autoBindLeadForSession rebinds live leadN session and skips already-bound session', async () => {
  const calls = []
  const session = { id: 'new-sid', header: { cwd: 'D:\\dev\\mcp', origin: 'root', delegationDepth: 0 } }
  const base = {
    cwdOf: () => 'D:\\dev\\mcp', projectOf: () => 'mcp',
    available: async () => true,
    bind: async (...args) => { calls.push(args) },
  }
  const stale = [{ n: 1, session: 'old-sid', cwd: 'D:\\dev\\mcp', project: 'mcp', task_id: 't-1' }]
  assert.equal(await autoBindLeadForSession(session, { agents: { get: (sid) => sid === 'old-sid' ? {} : undefined } }, {
    ...base, fetchBindings: async () => ({ bindings: stale }),
  }), true)
  assert.deepEqual(calls, [[1, 'new-sid', 'D:\\dev\\mcp', 'mcp', 't-1']])
  assert.equal(await autoBindLeadForSession(session, { agents: { get: () => undefined } }, {
    ...base,
    fetchBindings: async () => ({ bindings: [...stale, { n: 2, session: 'new-sid', cwd: 'other', project: 'other' }] }),
  }), false)
  assert.equal(calls.length, 1)
})

test('parseLeadSubInstruction extracts leadN only from the generated binding instruction', () => {
  assert.equal(parseLeadSubInstruction('请调用 tba_sub({1}) 工具完成 lead1 订阅绑定，不要运行 tba sub 命令。'), 1)
  assert.equal(parseLeadSubInstruction('请调用 tba_sub({12}) 工具完成 lead12 订阅绑定，不要运行 tba sub 命令。'), 12)
  assert.equal(parseLeadSubInstruction('you are lead'), 0)
  assert.equal(parseLeadSubInstruction('请调用 tba_sub({1}) 工具完成 lead2 订阅绑定，不要运行 tba sub 命令。'), 0)
})

test('bindLeadForNewSession binds generated lead instruction using persistent binding', async () => {
  const binds = []
  const diag = []
  const ok = await bindLeadForNewSession({}, {}, { sessionId: 'lead-sid', leadN: 1 }, {
    diag: (row) => diag.push(row),
    fetchBindings: async () => ({ bindings: [
      { n: 1, session: 'lead-sid', cwd: 'D:\\dev\\mcp', project: 'mcp', task_id: '' },
    ] }),
    bindExplicit: async (args) => { binds.push(args); return { ok: true, text: 'bound' } },
  })
  assert.equal(ok, true)
  assert.deepEqual(binds, [{ cwd: 'D:\\dev\\mcp', sessionId: 'lead-sid', leadN: 1, project: 'mcp' }])
  assert.equal(diag.at(-1).phase, 'lead-new-instruction-bound')
})

test('leadBindingsForCwd returns every matching session', () => {
  const rows = [
    { n: 1, session: '4', cwd: 'D:\\dev\\mcp', project: 'mcp' },
    { n: 1, session: '5', cwd: 'D:\\dev\\mcp', project: 'mcp' },
    { n: 2, session: '6', cwd: 'D:\\dev\\other', project: 'other' },
  ]
  assert.deepEqual(leadBindingsForCwd(rows, 'D:\\dev\\mcp', 'mcp').map((b) => b.session), ['4', '5'])
})

test('resolveWakeSessionIds collects all subscriptions for the same leadN', async () => {
  const diag = []
  const ids = await resolveWakeSessionIds({ sessionId: '4', text: 'hi', kind: 'mortis-task' }, {}, {
    diag: (row) => diag.push(row),
    fetchBindings: async () => ({ bindings: [
      { n: 1, session: '4', cwd: 'D:\\dev\\mcp', project: 'mcp' },
      { n: 1, session: '5', cwd: 'D:\\dev\\mcp', project: 'mcp' },
      { n: 2, session: '6', cwd: 'D:\\dev\\mcp', project: 'mcp' },
    ] }),
  })
  assert.deepEqual(ids, ['4', '5'])
})

test('resolveWakeSessionIds keeps single session when bindings unavailable', async () => {
  const ids = await resolveWakeSessionIds({ sessionId: '4' }, {}, {
    fetchBindings: async () => { throw new Error('offline') },
  })
  assert.deepEqual(ids, ['4'])
  assert.deepEqual(wakeSessionIds({ sessionIds: ['4', '5', '4'], sessionId: '5' }), ['4', '5'])
})

test('createDeliverOne broadcasts wake text to every session', async () => {
  const targets = []
  const deliverOne = createDeliverOne({ agents: { list: () => [] } }, {}, () => {}, { info() {} }, {
    deliver: async (_agents, _subagents, sessionId, text) => { targets.push([sessionId, text]); return true },
  })
  assert.equal(await deliverOne({ kind: 'mortis-task', text: 'hello', sessionIds: ['4', '5'] }), true)
  assert.deepEqual(targets.map(([sid]) => sid), ['4', '5'])
  assert.ok(targets.every(([, text]) => text === 'hello'))
})

test('createDeliverOne keeps single-session and root fallback behavior', async () => {
  const targets = []
  const deliverOne = createDeliverOne({ agents: { list: () => [] } }, {}, () => {}, { info() {}, warn() {} }, {
    deliver: async (_agents, _subagents, sessionId) => { targets.push(sessionId); return true },
  })
  assert.equal(await deliverOne({ kind: 'mortis-task', text: 'hello', sessionId: '4' }), true)
  assert.deepEqual(targets, ['4'])

  const sent = []
  const root = { id: 'root-1', session: { header: { origin: 'root' } }, send: (msg) => sent.push(msg) }
  const fallback = createDeliverOne({ agents: { list: () => [root] } }, {}, () => {}, { info() {}, warn() {} }, {
    deliver: async () => false,
  })
  assert.equal(await fallback({ kind: 'mortis-task', text: 'fallback-body', sessionIds: ['4', '5'] }), true)
  assert.equal(sent.length, 1)
  assert.ok(sent[0].content[0].text.includes('fallback-body'))
})
