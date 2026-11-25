/**
 * dsh-tba-bridge — 通过 HTTP POST /tba-bridge/wake 唤醒 DSH 会话；/tba-bridge/clear 固定模板截断。
 *
 * tba（用户回复 / task-ready）POST JSON 到本插件注册的 exact route：
 *   → token + loopback 校验
 *   → deliver(sessionId)：活体 agent.steer；已回收子代理走 subagents cold-resume
 *   → 两条都失败才 fallback 给活跃 root，文案按 kind 区分
 *
 * @module index.js
 */

import { mkdirSync, writeFileSync, appendFileSync, existsSync, readFileSync, chmodSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { homedir } from 'node:os'
import { randomUUID } from 'node:crypto'
import { spawn } from 'node:child_process'

// tba 的数据根：本地数据在 tba exe 同目录的 data\。
// 用 TBA_DATA_DIR 指向该目录；缺省回落到用户目录下的 tba\data
// （与 tba config.rs 的回落一致）。
function tbaDataDir() {
  if (process.env.TBA_DATA_DIR) return resolve(process.env.TBA_DATA_DIR)
  return join(homedir(), 'tba', 'data')
}

// dsh-llm 的 createUserMessage 只是：{...input, role:'user', id: randomUUID()}
// + structuredClone + deepFreeze。link 包解析不到 @deepseek-ai/dsh-llm（只对 host
// bundle 内的 dsh-ops 可见），所以这里手工构造等价结构，绕开模块解析。
// agent.send(message, target, wakeup) 直接 splice 进 inbox，不校验 brand symbol。
function makeUserMessage(text) {
  return {
    id: randomUUID(),
    role: 'user',
    source: { kind: 'tba-bridge', contributor: 'tba-bridge', revision: '0.1.0', turn: 0, step: 0 },
    content: [{ type: 'text', text }],
  }
}

// 把回复投给目标会话。目标子代理 settle 后会从 agents 注册表注销，但 Session
// 持久、仍在 subagentCatalog 里——此时 agents.get 找不到，需走 subagents.sendMessage
// 冷恢复（它会重建 subagent 树归属，比 agents.resume 干净）。sender 用持有该目标的
// 活 root。返回 true=已投；false=都失败，调用方走 fallback 兜底。
async function deliver(agents, subagents, sessionId, text, diag) {
  const live = agents.get?.(sessionId)
  if (live) {
    const msg = makeUserMessage(text)
    if (typeof live.steer === 'function') live.steer(msg)
    else live.send(msg, 'next-step', true)
    diag({ phase: 'steer', sessionId, targetId: live.id })
    return true
  }
  if (!subagents) { diag({ phase: 'no-subagents-service', sessionId }); return false }
  const roots = (agents.list?.() ?? [])
    .filter((a) => a && a.session?.header?.origin !== 'subagent')
  diag({ phase: 'deliver-scan', sessionId,
    allAgents: (agents.list?.() ?? []).map((a) => ({ id: a.id, origin: a.session?.header?.origin })),
    roots: roots.map((r) => r.id) })
  const ac = new AbortController()
  for (const root of roots) {
    try {
      const descendants = await subagents.listDescendants(root.id, ac.signal)
      // 子代理条目字段是 childId（persistence-catalog），老代码用 d.id 永远匹配不上。
      // 兼容 id/sessionId/childId 三种写法。
      const hit = (descendants ?? []).some((d) => d && (d.childId ?? d.id ?? d.sessionId) === sessionId)
      diag({ phase: 'cold-resume-scan', sessionId, rootId: root.id, descendants: (descendants ?? []).map((d) => d.childId ?? d.id ?? d.sessionId) })
      if (!hit) continue
      await subagents.sendMessage(
        root,
        sessionId,
        [{ type: 'text', text }],
        { signal: ac.signal },
      )
      diag({ phase: 'cold-resume', sessionId, rootId: root.id })
      return true
    } catch (e) {
      diag({ phase: 'cold-resume-error', sessionId, rootId: root.id, error: String(e?.message ?? e) })
    }
  }
  return false
}

// subagent prompt 第一行是 `DISPATCH aN <task_id>`；简报由 `tba task sub --tag aN --text ...`
// 写到本地 data/briefs/<task_id>.md，bridge 按 task_id 直接读这个文件注入。
// Teambition 备注回归纯报告槽，bridge 不再读备注当简报。
function parseDispatchTaskId(prompt) {
  const text = typeof prompt === 'string' ? prompt.trim() : ''
  const m = text.match(/^DISPATCH\s+a\d+\s+([^\s]+)/)
  return m ? m[1] : ''
}

// bridge 注入的简报保留任务正文、skill 状态与能力索引，其余 boilerplate 全丢。
export function compactBrief(full) {
  const text = typeof full === 'string' ? full.trim() : ''
  let body = ''
  const marker = text.indexOf('## 任务正文')
  if (marker >= 0) {
    const afterHeading = text.indexOf('\n', marker)
    if (afterHeading >= 0) {
      let end = text.indexOf('\n# 项目:', afterHeading)
      if (end < 0) end = text.indexOf('\n## 你的职责', afterHeading)
      if (end < 0) end = text.length
      body = text.slice(afterHeading + 1, end).trim()
    }
  }
  if (!body) body = text
  const skill = text.match(/^已启用 skill[^\n]*$/m)?.[0] ?? ''
  const skillLines = skill && skill !== '已启用 skill: 无' ? [skill, ''] : []
  return [
    body,
    '',
    ...skillLines,
    '- shot          看界面/验收 UI：一条命令出 png，后台窗口也能截',
    '- git-main      要提交推送：GitButler 项目自动走 but',
    '- release       要发版：生成 workflow / 打 tag / 等 CI',
    '- gui-notes     改 GUI 前先读：字体、黑体、别出豆腐块',
    '- no-console    【常驻】绝不弹黑框：所有命令都隐藏窗口调用',
    '- git-create    要新建/连接 GitHub 仓库：一条命令建好并推送，别装 gh',
    '- cap-author    要给 tba 加/改通用能力：走 cap 命令，别手写 AGENTS.md',
    '- dsh-plugin    写/改 dsh 插件前先读：dependencies/peerDependencies/bundles、ctx.inject、完全重启与残留进程红线',
    '- context-cost  要查某会话 token 开销/上下文组成：读投影缓存，不用开 UI',
    '- dsh-listener  写/改 tba sub 的 DSH serve 监听、bridge 或顶部后台监听 UI 前先读',
  ].join('\n').trimEnd()
}

// 按 task_id 读本地 brief 文件。文件必须存在且非空，失败走 DELEGATION_DENY。
// task_id 只用于拼文件名，先剥掉非安全字符，避免路径穿越。
function readLocalBrief(taskId) {
  const safe = String(taskId ?? '').replace(/[^A-Za-z0-9._-]/g, '_')
  const path = join(tbaDataDir(), 'briefs', `${safe}.md`)
  try {
    const full = readFileSync(path, 'utf8').trim()
    if (!full) return { error: 'empty-brief' }
    const brief = compactBrief(full)
    if (!brief) return { error: 'empty-brief' }
    return { brief, fullSize: full.length }
  } catch (e) {
    return { error: String(e?.message ?? e) }
  }
}


const leadAssistantText = new Map()
const leadUserText = new Map()


function safeSessionFile(sessionId) {
  return String(sessionId ?? '').replace(/[^A-Za-z0-9._-]/g, '_')
}

function assistantTextOf(message) {
  const blocks = message?.content ?? []
  return blocks
    .filter((block) => block?.type === 'text' && typeof block.text === 'string' && block.text.trim())
    .map((block) => block.text)
    .join('\n')
    .trim()
}

function isRootSession(session) {
  const h = session?.header ?? {}
  return h.origin !== 'subagent' && (h.delegationDepth ?? 0) === 0
}

// a19: 子代理只给最终答复，report 类命令与状态回写全由 bridge 兜底。
// dispatch 时记住 aN / session 对应的 task_id；turn/end(completed) 时取最后一条
// assistant 文本，截断到 119 字符，跑 tba ask <task_id> --done --text 写备注+状态。
const FINAL_ANSWER_MAX = 119

export function capFinalAnswer(text) {
  return String(text ?? '').replace(/\s+/g, ' ').trim().slice(0, FINAL_ANSWER_MAX)
}

export function isSubagentSession(session) {
  const h = session?.header ?? {}
  return h.origin === 'subagent' || (h.delegationDepth ?? 0) > 0
}

export function subagentReportArgs(taskId, finalAnswer) {
  return ['ask', String(taskId), '--done', '--text', capFinalAnswer(finalAnswer)]
}

// spawnFn / diag 可注入，单测用假进程验证「最终答复 -> 自动回写」。
export function createSubagentFinalRecorder({ spawnFn = spawn, diag = () => {} } = {}) {
  const tasks = new Map()
  const drafts = new Map()
  const written = new Set()

  const remember = (ids, taskId, tag = '') => {
    const id = String(taskId ?? '').trim()
    if (!id) return false
    const rec = { taskId: id, tag: String(tag ?? '').trim() }
    for (const raw of (Array.isArray(ids) ? ids : [ids])) {
      const key = String(raw ?? '').trim()
      if (key) tasks.set(key, rec)
    }
    return true
  }

  const find = (...ids) => {
    for (const raw of ids) {
      const hit = tasks.get(String(raw ?? '').trim())
      if (hit) return hit
    }
    return null
  }

  const onSessionEvent = (session, event) => {
    if (!isSubagentSession(session)) return false
    const key = String(session?.id ?? '').trim()
    if (!key) return false
    if (event?.type === 'assistant/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) drafts.set(key, text)
      return false
    }
    if (event?.type !== 'turn/end' || event.data?.reason?.kind !== 'completed') return false
    const answer = capFinalAnswer(drafts.get(key))
    drafts.delete(key)
    const mark = key + '|' + answer
    const dup = written.has(mark)
    const rec = find(key, session?.name, session?.header?.name)
    if (!answer || !rec || dup) {
      diag({ phase: 'final-answer-skip', sessionId: key, hasAnswer: !!answer, hasTask: !!rec, duplicate: dup })
      return false
    }
    if (written.size > 1000) written.clear()
    written.add(mark)
    const args = subagentReportArgs(rec.taskId, answer)
    try {
      const child = spawnFn('tba', args, {
        detached: true,
        stdio: 'ignore',
        windowsHide: true,
        env: { ...process.env, DSH_SESSION_ID: key },
      })
      child?.on?.('error', () => {})
      child?.unref?.()
      diag({ phase: 'final-answer-written', sessionId: key, tag: rec.tag, taskId: rec.taskId, chars: answer.length })
      return true
    } catch (error) {
      diag({ phase: 'final-answer-write-failed', sessionId: key, taskId: rec.taskId, error: String(error?.message ?? error) })
      return false
    }
  }

  return { remember, find, onSessionEvent, tasks, drafts }
}

// lead 会话用量：DSH 投影缓存 tokenUsage.totals -> 与 UI 同款费用/积分，
// 由 tba lead-usage 写进 lead task 备注最后一行。只跟 root 会话走。
// 写的是「本轮增量」不是会话累计总量：按 DSH_SESSION_ID 分别记上次上报快照，
// 本次 = 当前 totals - 该会话上次快照（新会话从 0 起），各会话互不串账。
function dshProfileDir() {
  if (process.env.DSH_PROFILE_DIR) return resolve(process.env.DSH_PROFILE_DIR)
  return join(homedir(), '.dsh')
}

function projectionSessionsDir() {
  let dir = dshProfileDir()
  for (;;) {
    const candidate = join(dir, 'storages', 'session_projcache', 'sessions')
    if (existsSync(candidate)) return candidate
    const parent = resolve(dir, '..')
    if (parent === dir) break
    dir = parent
  }
  return join(dshProfileDir(), 'storages', 'session_projcache', 'sessions')
}

// 与 dsh-client-ui-chat-cost/cost.js 同一套单价：输入 0.5 / 缓存读 0.02 / 输出 2 元每 1M。
export function formatUsageCost(usage) {
  const uncached = usage?.uncachedInputTokens || 0
  const cacheRead = usage?.cacheReadTokens || 0
  const cacheWrite = usage?.cacheWriteTokens || 0
  const output = usage?.outputTokens || 0
  const cost = (uncached + cacheWrite) / 1e6 * 0.5 + cacheRead / 1e6 * 0.02 + output / 1e6 * 2
  return { cost: cost.toFixed(4), credits: (cost / 0.07).toFixed(2) }
}

// 紧凑数字：517 / 12.2K / 517K / 1.2M，与聊天用量 pill 同款口径。
export function formatCompactTokens(total) {
  if (total < 1000) return String(total)
  const scaled = (candidate) => candidate >= 100
    ? String(Math.round(candidate))
    : String(Math.round(candidate * 10) / 10)
  return scaled(total / 1000) + 'K'
}

export function formatLeadUsageLine(usage) {
  if (!usage) return ''
  const total = (usage.uncachedInputTokens || 0) + (usage.cacheReadTokens || 0)
    + (usage.cacheWriteTokens || 0) + (usage.outputTokens || 0)
  if (total === 0) return ''
  const { cost, credits } = formatUsageCost(usage)
  return `用量 ${formatCompactTokens(total)} tok ￥${cost}/${credits}积分`
}

// 每个 DSH_SESSION_ID 独立记一份「上次已上报的累计快照」。新会话没有快照 = 从 0 起，
// 插件重启也会清空快照（下一轮按该会话当前累计重新起账），绝不拿全局累计当本轮用量。
const leadUsageBaselines = new Map()

function usageBuckets(usage) {
  return {
    uncachedInputTokens: usage?.uncachedInputTokens || 0,
    cacheReadTokens: usage?.cacheReadTokens || 0,
    cacheWriteTokens: usage?.cacheWriteTokens || 0,
    outputTokens: usage?.outputTokens || 0,
  }
}

// 本轮用量 = 当前累计 - 该会话上次上报累计；写备注前先把快照推进到当前累计。
// 缓存回退/重置时增量按 0 兜底，不写负数。返回 null 表示本轮无新增 token。
export function roundUsageForSession(sessionId, totals) {
  if (!totals) return null
  const key = safeSessionFile(sessionId)
  const now = usageBuckets(totals)
  const prev = leadUsageBaselines.get(key) ?? usageBuckets(null)
  const delta = {
    uncachedInputTokens: Math.max(0, now.uncachedInputTokens - prev.uncachedInputTokens),
    cacheReadTokens: Math.max(0, now.cacheReadTokens - prev.cacheReadTokens),
    cacheWriteTokens: Math.max(0, now.cacheWriteTokens - prev.cacheWriteTokens),
    outputTokens: Math.max(0, now.outputTokens - prev.outputTokens),
  }
  leadUsageBaselines.set(key, now)
  const roundTotal = delta.uncachedInputTokens + delta.cacheReadTokens
    + delta.cacheWriteTokens + delta.outputTokens
  return roundTotal > 0 ? delta : null
}

// sessionsDir 只给单测注入；生产走 DSH_PROFILE_DIR 向上找 storages/session_projcache/sessions。
// 读的是「本轮增量」，不是投影缓存里的会话累计总量。
export function readLeadUsageLine(sessionId, sessionsDir) {
  if (!sessionId) return ''
  const dir = sessionsDir ?? projectionSessionsDir()
  const file = join(dir, String(sessionId).replace(/[^A-Za-z0-9._-]/g, '_') + '.json')
  try {
    const v = JSON.parse(readFileSync(file, 'utf8'))
    const totals = v?.record?.rows?.tokenUsage?.val?.totals
    return formatLeadUsageLine(roundUsageForSession(sessionId, totals))
  } catch { return '' }
}

// 本轮会话内容：用户最后一条 + lead 本轮回复。bridge 每轮整段覆盖，不保留旧备注。
export function composeLeadTurnContent(userText, assistantText) {
  const user = String(userText ?? '').trim()
  const answer = String(assistantText ?? '').trim()
  if (user && answer) return `用户：${user}\n\n${answer}`
  return user || answer
}

// 只写 note：会话内容 + 用量行都交给 lead-usage，绝不走 lead-mirror 的「待回复」字段。
export function leadUsageArgs(sessionId, content, usageLine) {
  return ['lead-usage', '--session-id', sessionId, '--content', content, '--usage', usageLine]
}

function flushLeadUsage(session) {
  const sid = session?.id ?? ''
  const key = safeSessionFile(sid)
  const content = composeLeadTurnContent(leadUserText.get(key), leadAssistantText.get(key))
  leadUserText.delete(key)
  leadAssistantText.delete(key)
  const line = readLeadUsageLine(sid)
  if (!sid || !content || !line) return
  try {
    const child = spawn('tba', leadUsageArgs(sid, content, line), {
      detached: true,
      stdio: 'ignore',
      windowsHide: true,
    })
    child.on('error', () => {})
    child.unref?.()
  } catch {}
}

const DELEGATION_DENY =
  '未找到子代理简报：正常派活只需 tba task sub --tag aN --text "<简报正文>"（bridge 自动激活 subagent）；手动补派才调 subagent，prompt 只贴 `DISPATCH aN <task_id>` 一行，bridge 按 task_id 读本地 briefs/<task_id>.md 注入。无 task_id 或 brief 文件不存在/为空不许派。'

const WAKE_PATH = '/tba-bridge/wake'
// tba task sub 建任务并落 brief 后 POST 这里：bridge 直接激活/复用 subagent。
// DISPATCH 行仍由 CLI 打到 stdout 当日志回执，lead 不再手工复制去调 subagent。
const DISPATCH_PATH = '/tba-bridge/dispatch'
const CLEAR_PATH = '/tba-bridge/clear'
// tba sub 启动若 env DSH_SESSION_ID 缺失，按工作区 cwd 从这里取当前 listener 的 session id。
const SESSION_PATH = '/tba-bridge/session'
// Host-level read/stop views of the preset's serve listener registry. The
// preset scope cannot reliably resolve webServer; the bridge bundle can.
const SERVE_LIST_PATH = '/tba-serve/listeners'
const SERVE_KILL_PATH = '/tba-serve/kill'
const SERVE_REGISTRY_KEY = Symbol.for('dsh-tba-bridge.serve-listeners.v1')
const SERVE_TERMINAL = new Set(['completed', 'killed', 'failed'])
const CLEAR_SUMMARY_TEXT = '[tba-clear] 历史已按固定模板截断；本次未调用 LLM 摘要。'
const CLEAR_COMMAND_USAGE = 'Usage: /tba clear'
const MAX_BODY_BYTES = 64 * 1024

// clear 会临时替换共享的 compaction.summarize；用一条 Promise 链串行化，避免并发串扰。
let clearMutex = Promise.resolve()
function withClearMutex(task) {
  const run = clearMutex.then(task, task)
  clearMutex = run.then(() => {}, () => {})
  return run
}

function bridgeToken() {
  const env = process.env.TBA_BRIDGE_TOKEN?.trim()
  if (env) return env
  const path = join(tbaDataDir(), '_bridge-token')
  try {
    if (!existsSync(path)) {
      mkdirSync(tbaDataDir(), { recursive: true })
      writeFileSync(path, randomUUID(), { mode: 0o600 })
      try { chmodSync(path, 0o600) } catch {}
    }
    const token = readFileSync(path, 'utf8').trim()
    if (token) return token
  } catch {}
  return ''
}

function isLoopback(req) {
  const addr = req.socket?.remoteAddress ?? ''
  return addr === '127.0.0.1' || addr === '::1' || addr === '::ffff:127.0.0.1'
}

function sendJson(res, status, body) {
  res.statusCode = status
  res.setHeader('content-type', 'application/json; charset=utf-8')
  res.setHeader('cache-control', 'no-store')
  res.end(JSON.stringify(body))
}

async function readBoundedBody(req) {
  const chunks = []
  let size = 0
  for await (const chunk of req) {
    size += chunk.length
    if (size > MAX_BODY_BYTES) return null
    chunks.push(chunk)
  }
  return Buffer.concat(chunks, size).toString('utf8')
}

function serveRegistry() {
  if (globalThis[SERVE_REGISTRY_KEY] === undefined) globalThis[SERVE_REGISTRY_KEY] = new Map()
  return globalThis[SERVE_REGISTRY_KEY]
}

function publicServeJob(rec) {
  return {
    id: rec.id,
    kind: 'serve',
    label: 'tba sub',
    status: rec.status,
    ...rec.detail !== undefined ? { detail: rec.detail } : {},
    startedAt: rec.startedAt,
    ...rec.finishedAt !== undefined ? { finishedAt: rec.finishedAt } : {},
  }
}

// Mirrors tba-tool-serve's requestStop: do not mark terminal here; the spawned
// process settles the record when it actually exits.
function stopServeListener(rec, reason) {
  if (!SERVE_TERMINAL.has(rec.status)) {
    rec.controller?.abort(reason)
    rec.proc?.kill()
    rec.status = 'stopping'
    return { outcome: 'cancellation-requested', job: publicServeJob(rec) }
  }
  return { outcome: 'already-finished', job: publicServeJob(rec) }
}

function resolveWebServer(ctx) {
  try {
    const root = ctx.root
    if (root?.webServer) return root.webServer
    if (root?.get) return root.get('webServer')
  } catch {}
  try {
    if (ctx.webServer) return ctx.webServer
    if (ctx.get) return ctx.get('webServer')
  } catch {}
  return undefined
}

function wakeText(kind, payload) {
  const body = typeof payload.text === 'string' ? payload.text : ''
  const taskId = typeof payload.taskId === 'string' ? payload.taskId : ''
  const role = typeof payload.role === 'string' ? payload.role : ''
  // wake payload 只带 taskId + role；不再有 claimId/claim= 文案。
  const ref = [taskId ? `taskId=${taskId}` : '', role ? `role=${role}` : ''].filter(Boolean).join(' ')
  if (kind === 'mortis-task') {
    return `[MORTIS_TASK] ${body}`
  }
  if (kind === 'task-ready') {
    return `[tba 就绪] ${ref || 'taskId=?'} ${payload.dispatchPath || '?'}\n${body}`
  }
  return `[tba 回复] ${ref}\n${body}`
}

function isTbaToolServeCompletionNotice(message) {
  if (message?.source?.form !== 'notice') return false
  if (message.source.kind === 'tba-tool-serve') return true
  if (message.source.kind !== 'tool-jobs') return false
  // DSH 的完成通知 summary 形如 `${job.kind} ${job.label} [status: …]`。
  // 按 job kind 而不是 label 匹配：所有 serve_* job 的结算都静音，普通 job 照常唤醒。
  const summary = message.source.summary
  if (typeof summary === 'string' && /^serve(?:\s|$)/.test(summary)) return true
  const text = message.content?.[0]?.text
  return typeof text === 'string' && /^background job serve-/.test(text)
}

// 快路径：把四个投递入口包在实例与原型上，serve job 的结算 notice 进不了 inbox。
// 只包 send 不够：followup/steer/inject 在原型上直接调 this.send，绕开实例上的 send。
// dsh-tool-jobs 的普通 completion（包括其他 job kill 的结算）必须照常唤醒；这里只静音
// source.kind === 'tba-tool-serve' 或 summary 以 `serve` 开头的 job 通知（任何 serve_* job）。
const TBA_TOOL_SERVE_COMPLETION_FILTER_ENTRY = Symbol.for('dsh-tba-bridge.tba-tool-serve-completion-notice')
function installTbaToolServeCompletionNoticeFilter(agent, diag = () => {}) {
  if (!agent) return
  // clear/resume 会把同一会话换成新的 agent 实例；只包实例会漏掉新对象。
  // 实例 + 原型都包：原型保证之后新建/替换的 agent 也走同一拦截器。
  const proto = Object.getPrototypeOf(agent)
  const targets = proto && proto !== Object.prototype && !proto[TBA_TOOL_SERVE_COMPLETION_FILTER_ENTRY]
    ? [agent, proto]
    : [agent]
  const patched = []
  for (const target of targets) {
    if (!target || target[TBA_TOOL_SERVE_COMPLETION_FILTER_ENTRY]) continue
    const methods = {}
    for (const name of ['send', 'followup', 'steer', 'inject']) {
      const original = target[name]
      if (typeof original !== 'function') continue
      methods[name] = original
      target[name] = function (...args) {
        if (isTbaToolServeCompletionNotice(args[0])) {
          diag({ phase: 'serve-notice-dropped-fast', agentId: this?.id, method: name, messageId: args[0]?.id })
          return
        }
        return original.apply(this, args)
      }
    }
    if (Object.keys(methods).length === 0) continue
    try {
      Object.defineProperty(target, TBA_TOOL_SERVE_COMPLETION_FILTER_ENTRY, { value: true, enumerable: false })
      patched.push(target === agent ? 'instance' : 'prototype')
    } catch {}
  }
  if (patched.length) diag({ phase: 'serve-filter-installed', agentId: agent.id, targets: patched })
}

// 抽风循环判定阈值。用户口径「抽风两三次就截断」：
// REPEAT_THRESHOLD 次相同调用算「一次抽风」，攒够 TRIP_LIMIT 次就 cancel。
// 调小更容易断（阈值 1 = 一出现重复立刻断），调大更宽容。
const REPEAT_THRESHOLD = 3
const TRIP_LIMIT = 2

// 参数序列化前做深 key 排序：同一个调用换参数书写顺序也算同一次。
function canonicalize(value) {
  if (Array.isArray(value)) return value.map(canonicalize)
  if (value && typeof value === 'object') {
    const out = {}
    for (const k of Object.keys(value).sort()) out[k] = canonicalize(value[k])
    return out
  }
  return value
}

export const name = 'dsh-tba-bridge'
export const inject = ['agents', 'subagents', 'commands']

export function apply(ctx, config = {}) {
  const logger = ctx.logger ?? console
  const dir = tbaDataDir()
  const diagPath = join(dir, '_bridge-status.json')
  const diagLogPath = join(dir, '_bridge-debug.jsonl')
  const diag = (extra) => {
    try {
      const row = { at: new Date().toISOString(), dir, ctxHasAgents: !!ctx.agents, ...extra }
      writeFileSync(diagPath, JSON.stringify(row, null, 2))
      appendFileSync(diagLogPath, JSON.stringify(row) + '\n')
    } catch {}
  }
  diag({ phase: 'started', mode: 'http' })
  const finalRecorder = createSubagentFinalRecorder({ diag })
  // serve_* job（tba sub 常驻监听）结束的 completion notice 是噪音，一律静音。
  // dsh-tool-jobs 的普通 completion，包括其他 job kill 的结算，必须照常唤醒；其它 label / 唤醒不动。
  // 两道拦截，从早到晚：agent.send（根本进不了 inbox）→ inbox/inserted（已进就摘掉）。
  // 不动 tool-jobs 的 pending / source.kind，也不按 command text 猜测。
  const guardTbaToolServeCompletion = (agent) => {
    try {
      installTbaToolServeCompletionNoticeFilter(agent, diag)
      return true
    } catch (error) {
      logger.warn?.(`dsh-tba-bridge: 安装 tba-tool-serve completion notice 过滤失败 ${agent?.id ?? '?'}: ${error?.message ?? error}`)
      return false
    }
  }
  // 插件加载前就存在的 agent 也要装上：agent/created 不会再发一次，
  // 这正是旧实现漏掉「当前 agent」的那条路径。
  const agentRegistry = ctx.agents ?? ctx.get?.('agents')
  for (const agent of agentRegistry?.list?.() ?? []) guardTbaToolServeCompletion(agent)
  ctx.on('agent/created', ({ agent }) => { guardTbaToolServeCompletion(agent) }, { global: true })
  ctx.on('agent/inbox/inserted', ({ agent, message }) => {
    if (!isTbaToolServeCompletionNotice(message)) return
    try {
      agent?.inbox?.remove?.(message.id)
      logger.info?.(`dsh-tba-bridge: 摘掉 tba-tool-serve completion notice ${agent?.id ?? '?'}/${message.id}`)
      diag({ phase: 'tba-tool-serve-completion-notice-removed', agentId: agent?.id })
    } catch (error) {
      logger.warn?.(`dsh-tba-bridge: 摘掉 tba-tool-serve completion notice 失败 ${agent?.id ?? '?'}: ${error?.message ?? error}`)
    }
  }, { global: true, prepend: true })

  const token = bridgeToken()
  if (!token) logger.warn?.('dsh-tba-bridge: 无法创建/读取 token，HTTP wake 不可用')

  const deliverOne = async (payload) => {
    const kind = payload.kind === 'task-ready' ? 'task-ready' : payload.kind === 'mortis-task' ? 'mortis-task' : 'reply'
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId : ''
    if (!sessionId) { diag({ phase: 'invalid-payload', kind }); return false }
    const agents = ctx.agents ?? ctx.get?.('agents')
    if (!agents) { diag({ phase: 'no-agents', kind, sessionId }); return false }
    const text = wakeText(kind, payload)
    const subagents = ctx.subagents ?? ctx.get?.('subagents')
    let done = false
    try { done = await deliver(agents, subagents, sessionId, text, diag) } catch (e) {
      diag({ phase: 'deliver-error', kind, sessionId, error: String(e?.message ?? e) })
    }
    if (done) {
      logger.info?.(`dsh-tba-bridge: ${kind} 唤醒 ${sessionId}`)
      return true
    }
    // 目标会话和 cold-resume 都失败：兜底投给活跃 root，但别把 kind 混成用户回复。
    const roots = (agents.list?.() ?? [])
      .filter((a) => a && a.session?.header?.origin !== 'subagent')
    const agent = roots[0]
    if (!agent) { diag({ phase: 'agent-missing', kind, sessionId }); return false }
    try {
      const msgText = kind === 'task-ready'
        ? `[tba 就绪/会话丢失] taskId=${payload.taskId || '?'}\nrole=${payload.role || '?'}\n${payload.dispatchPath || '?'}\n${text}`
        : `[tba 回复/会话丢失] ${text}`
      const msg = makeUserMessage(msgText)
      if (typeof agent.steer === 'function') agent.steer(msg)
      else agent.send(msg, 'next-step', true)
      logger.info?.(`dsh-tba-bridge: 回退唤醒主会话 ${agent.id}（${kind}，原会话 ${sessionId} 无法冷恢复）`)
      diag({ phase: 'fallback-root', kind, sessionId, targetId: agent.id })
      return true
    } catch (e) {
      logger.warn?.(`dsh-tba-bridge: 回退注入 ${sessionId} 失败: ${e?.message ?? e}`)
      diag({ phase: 'inject-error', kind, sessionId, error: String(e?.message ?? e) })
      return false
    }
  }

  const wakeHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'POST') { res.statusCode = 405; res.setHeader('allow', 'POST'); res.end(); return }
    if (String(req.headers['content-type'] || '').split(';', 1)[0].trim().toLowerCase() !== 'application/json') {
      sendJson(res, 415, { ok: false, error: 'content-type must be application/json' }); return
    }
    if (!token || req.headers['x-tba-bridge-token'] !== token) {
      sendJson(res, 401, { ok: false, error: 'bad token' }); return
    }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { ok: false, error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { ok: false, error: 'invalid json' }); return }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      sendJson(res, 400, { ok: false, error: 'payload must be object' }); return
    }
    const ok = await deliverOne(payload)
    sendJson(res, ok ? 200 : 503, { ok })
  }

  // 原子派活：tba task sub 建任务 + 写 brief 后 POST 这里，bridge 直接激活/复用 subagent。
  // 同名 aN 已有活着的 subagent -> send_message 继续（idle 会开新 turn）；没有才 startActivation。
  // 走 subagents service 而不是 tools 调用：不消耗 lead 一轮模型推理，也不靠 lead 拼 DISPATCH 行。
  // DISPATCH 仍打印给日志/task id 回执用。
  const dispatchHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'POST') {
      res.setHeader('allow', 'POST')
      sendJson(res, 405, { ok: false, error: 'method not allowed' })
      return
    }
    if (String(req.headers['content-type'] || '').split(';', 1)[0].trim().toLowerCase() !== 'application/json') {
      sendJson(res, 415, { ok: false, error: 'content-type must be application/json' })
      return
    }
    if (!token || req.headers['x-tba-bridge-token'] !== token) {
      sendJson(res, 401, { ok: false, error: 'bad token' })
      return
    }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { ok: false, error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { ok: false, error: 'invalid json' }); return }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      sendJson(res, 400, { ok: false, error: 'payload must be object' })
      return
    }
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId.trim() : ''
    const tag = typeof payload.tag === 'string' ? payload.tag.trim() : ''
    const taskId = typeof payload.taskId === 'string' ? payload.taskId.trim() : ''
    if (!sessionId || !/^a\d{1,3}$/.test(tag) || !taskId) {
      sendJson(res, 400, { ok: false, error: 'sessionId/tag/taskId 必填，tag 形如 a6' })
      return
    }
    const { brief, error } = readLocalBrief(taskId)
    if (error) {
      diag({ phase: 'dispatch-brief-denied', taskId, error })
      sendJson(res, 404, { ok: false, error: 'brief unavailable: ' + error })
      return
    }
    const agents = ctx.agents ?? ctx.get?.('agents')
    const subagents = ctx.subagents ?? ctx.get?.('subagents')
    if (!agents || !subagents || typeof subagents.startActivation !== 'function') {
      diag({ phase: 'dispatch-service-missing', sessionId, hasAgents: !!agents, hasSubagents: !!subagents,
        hasStart: typeof subagents?.startActivation, hasSend: typeof subagents?.sendMessage, hasList: typeof subagents?.listDescendants })
      sendJson(res, 503, { ok: false, error: 'agents/subagents unavailable' })
      return
    }
    // parent 必须是活体 lead agent：startActivation 会校验 registry 里的同一实例。
    // sessionId 找不到时用活跃 root 兜底，跟 wake 的回退口径一致。
    const parent = agents.get?.(sessionId)
      ?? (agents.list?.() ?? []).find((a) => a && isRootSession(a.session))
    if (!parent) {
      diag({ phase: 'dispatch-parent-missing', sessionId })
      sendJson(res, 503, { ok: false, error: 'live lead agent not found' })
      return
    }
    // 预设里 spawn 对应 subagent、fork 对应 subagent_fork；原子派活走普通 subagent。
    const provider = ['spawn', 'fork', 'acp']
      .map((name) => subagents.getProvider?.(name))
      .find((p) => p && typeof p.name === 'string')
    if (!provider) {
      diag({ phase: 'dispatch-provider-missing', sessionId })
      sendJson(res, 503, { ok: false, error: 'no subagent provider registered' })
      return
    }
    const title = typeof payload.title === 'string' ? payload.title.trim() : ''
    const ac = new AbortController()
    try {
      // 同名 aN 已经有活着的 subagent 就直接复用：send_message 会把 brief 送进它的 inbox，
      // idle agent 会开新 turn；绝不 startActivation，否则 DSH name 唯一约束报 503。
      // listDescendants 的 catalog row 带 name（创建时写入的 aN）与 id/childId/sessionId。
      let existing = null
      if (typeof subagents.listDescendants === 'function' && typeof subagents.sendMessage === 'function') {
        const descendants = await subagents.listDescendants(parent.id, ac.signal)
        existing = (descendants ?? []).find((d) => d && d.kind !== 'diagnostic'
          && (d.name === tag || d.path === tag || d.label === tag)
          && (d.id ?? d.childId ?? d.sessionId))
      }
      if (existing) {
        const targetId = existing.id ?? existing.childId ?? existing.sessionId
        // DSH 没有受支持的 rename API；同名复用就是纯 send_message，
        // 绝不追加 descriptor/catalog 伪造改名（会复制出第二条同名子代理）。
        await subagents.sendMessage(
          parent,
          targetId,
          [{ type: 'text', text: brief }],
          { signal: ac.signal },
        )
        finalRecorder.remember([targetId, tag], taskId, tag)
        diag({ phase: 'dispatch-reused', sessionId, taskId, tag, childId: targetId })
        sendJson(res, 200, { ok: true, reused: true, name: tag, childId: targetId })
        return
      }
      const started = await subagents.startActivation({
        provider: provider.name,
        label: title || tag,
        name: tag,
        prompt: [{ type: 'text', text: brief }],
        parent,
        signal: ac.signal,
        delivery: 'parent',
      })
      finalRecorder.remember([started?.childId, started?.name, tag], taskId, tag)
      diag({ phase: 'dispatch-activated', sessionId, taskId, tag, childId: started?.childId, name: started?.name })
      sendJson(res, 200, { ok: true, reused: false, name: started?.name ?? tag, childId: started?.childId ?? '' })
    } catch (e) {
      const message = String(e?.message ?? e)
      diag({ phase: 'dispatch-error', sessionId, taskId, tag, error: message })
      sendJson(res, 503, { ok: false, error: message })
    }
  }

  const clearOne = async (sessionId) => withClearMutex(async () => {
    const agents = ctx.agents ?? ctx.get?.('agents')
    if (!agents) return { status: 503, body: { ok: false, error: 'agents unavailable' } }
    const agent = (agents.list?.() ?? []).find((a) => a
      && (a.id === sessionId || a.session?.id === sessionId)
      && a.session?.header?.origin !== 'subagent')
    if (!agent) return { status: 404, body: { ok: false, error: 'live lead agent not found' } }
    const compaction = ctx.get?.('compaction')
    if (!compaction || typeof compaction.compactNow !== 'function') {
      return { status: 503, body: { ok: false, error: 'compaction unavailable' } }
    }
    const hadOwnSummarize = Object.prototype.hasOwnProperty.call(compaction, 'summarize')
    const originalSummarize = compaction.summarize
    if (typeof originalSummarize !== 'function') {
      return { status: 503, body: { ok: false, error: 'summarize hook unavailable' } }
    }
    try {
      compaction.summarize = async () => ({
        summary: [{ type: 'text', text: CLEAR_SUMMARY_TEXT }],
        provider: 'tba-clear',
        model: 'template',
      })
    } catch (error) {
      return { status: 500, body: { ok: false, error: `cannot override summarize: ${error?.message ?? error}` } }
    }
    try {
      const result = await compaction.compactNow(agent, new AbortController().signal)
      return { status: 200, body: { ok: true, shadowed: result?.shadowedSeqs?.length ?? 0 } }
    } catch (error) {
      return { status: 500, body: { ok: false, error: String(error?.message ?? error) } }
    } finally {
      if (hadOwnSummarize) compaction.summarize = originalSummarize
      else delete compaction.summarize
      diag({ phase: 'clear-done', sessionId, agentId: agent.id })
    }
  })

  // HTTP /tba-bridge/clear 与 /tba clear 共用 clearOne；这里只把结果翻成 CommandResult。
  const clearCommandResult = (outcome) => {
    if (outcome.status === 200) {
      const shadowed = Number(outcome.body?.shadowed ?? 0) || 0
      return { kind: 'success', text: `已清空当前会话上下文（截断 ${shadowed} 条历史；子代理保留）。` }
    }
    return { kind: 'error', text: String(outcome.body?.error ?? `clear failed with HTTP ${outcome.status}`) }
  }

  const clearHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'POST') {
      res.setHeader('allow', 'POST')
      sendJson(res, 405, { ok: false, error: 'method not allowed' })
      return
    }
    if (String(req.headers['content-type'] || '').split(';', 1)[0].trim().toLowerCase() !== 'application/json') {
      sendJson(res, 415, { ok: false, error: 'content-type must be application/json' }); return
    }
    if (!token || req.headers['x-tba-bridge-token'] !== token) {
      sendJson(res, 401, { ok: false, error: 'bad token' }); return
    }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { ok: false, error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { ok: false, error: 'invalid json' }); return }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      sendJson(res, 400, { ok: false, error: 'payload must be object' }); return
    }
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId.trim() : ''
    if (!sessionId) { sendJson(res, 400, { ok: false, error: 'sessionId must be non-empty string' }); return }
    const outcome = await clearOne(sessionId)
    sendJson(res, outcome.status, outcome.body)
  }

  // tba sub 启动兜底：env 没带 DSH_SESSION_ID 时按 cwd 取活跃 listener 的 sessionId。
  // serve_start 在会话变更时会重起 listener 并更新 registry，这里拿到的就是当前会话。
  const sessionHandler = (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'GET') { res.setHeader('allow', 'GET'); sendJson(res, 405, { error: 'method not allowed' }); return }
    if (!token || req.headers['x-tba-bridge-token'] !== token) {
      sendJson(res, 401, { ok: false, error: 'bad token' }); return
    }
    const cwd = req.headers['x-tba-workdir']
    if (typeof cwd !== 'string' || cwd.length === 0) {
      sendJson(res, 400, { ok: false, error: 'x-tba-workdir required' }); return
    }
    let hit
    for (const rec of serveRegistry().values()) {
      if (!SERVE_TERMINAL.has(rec.status) && rec.cwd === cwd && rec.sessionId) { hit = rec; break }
    }
    if (!hit) { sendJson(res, 404, { ok: false, error: 'no live listener for cwd' }); return }
    sendJson(res, 200, { ok: true, sessionId: hit.sessionId })
  }

  const serveListHandler = (req, res) => {
    if (req.method !== 'GET') {
      res.setHeader('allow', 'GET')
      sendJson(res, 405, { error: 'method not allowed' })
      return
    }
    sendJson(res, 200, [...serveRegistry().values()].map(publicServeJob))
  }

  const serveKillHandler = async (req, res) => {
    if (req.method !== 'POST') {
      res.setHeader('allow', 'POST')
      sendJson(res, 405, { error: 'method not allowed' })
      return
    }
    try {
      const raw = await readBoundedBody(req)
      if (raw === null) { sendJson(res, 413, { error: 'payload too large' }); return }
      let payload
      try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { error: 'invalid json' }); return }
      if (payload === null || typeof payload !== 'object' || Array.isArray(payload)
        || typeof payload.job_id !== 'string' || payload.job_id.length === 0) {
        sendJson(res, 400, { error: 'invalid job_id: expected a non-empty string' })
        return
      }
      const rec = serveRegistry().get(payload.job_id)
      if (!rec) { sendJson(res, 404, { error: 'unknown serve listener ' + payload.job_id }); return }
      const reason = typeof payload.reason === 'string' ? payload.reason : 'web header'
      sendJson(res, 200, stopServeListener(rec, reason))
    } catch (error) {
      if (!res.writableEnded) sendJson(res, 500, { error: String(error?.message ?? error) })
    }
  }

  ctx.effect(() => {
    const webServer = resolveWebServer(ctx)
    const dispose = webServer?.register?.({ kind: 'exact', path: WAKE_PATH, handler: wakeHandler })
    const disposeDispatch = webServer?.register?.({ kind: 'exact', path: DISPATCH_PATH, handler: dispatchHandler })
    const disposeClear = webServer?.register?.({ kind: 'exact', path: CLEAR_PATH, handler: clearHandler })
    const disposeSession = webServer?.register?.({ kind: 'exact', path: SESSION_PATH, handler: sessionHandler })
    const disposeServeList = webServer?.register?.({ kind: 'exact', path: SERVE_LIST_PATH, handler: serveListHandler })
    const disposeServeKill = webServer?.register?.({ kind: 'exact', path: SERVE_KILL_PATH, handler: serveKillHandler })
    if (!dispose || !disposeDispatch || !disposeClear || !disposeSession || !disposeServeList || !disposeServeKill) {
      logger.warn?.('dsh-tba-bridge: webServer 不可用，HTTP wake/dispatch/clear/session/serve 路由未注册')
    }
    return () => { dispose?.(); disposeDispatch?.(); disposeClear?.(); disposeSession?.(); disposeServeList?.(); disposeServeKill?.() }
  }, 'dsh-tba-bridge: HTTP wake/clear/serve routes')

  // /tba clear：与 HTTP clear 走同一个 clearOne；命令名只取首段，子命令由 rawInput 判定。
  ctx.effect(() => {
    if (!ctx.commands?.register) {
      logger.warn?.('dsh-tba-bridge: commands 不可用，/tba 命令未注册')
      return
    }
    return ctx.commands.register({
      name: 'tba',
      description: 'tba clear: 清空当前 lead 会话上下文并保留子代理',
      input: { hint: 'clear' },
      handler: (invocation) => {
        if (invocation.rawInput.trim() !== 'clear') return { kind: 'error', text: CLEAR_COMMAND_USAGE }
        const agent = invocation.agent
        const sessionId = agent?.session?.id ?? agent?.id
        if (!sessionId) return { kind: 'error', text: '无法定位当前会话' }
        return clearOne(sessionId).then(clearCommandResult)
      },
    })
  }, 'dsh-tba-bridge: /tba command')

  ctx.on('tools/pre-execute', async (exec, next) => {
    // 每次工具调用再兜一次：clear/resume 换实例或被前面监听器漏掉的 agent 都能补上。
    if (exec?.agent) guardTbaToolServeCompletion(exec.agent)
    if (exec.name !== 'subagent' && exec.name !== 'subagent_fork') return next()
    const args = exec.arguments && typeof exec.arguments === 'object' && !Array.isArray(exec.arguments) ? exec.arguments : {}
    const prompt = typeof args.prompt === 'string' ? args.prompt.trim() : ''
    const taskId = parseDispatchTaskId(prompt)
    if (!taskId) { diag({ phase: 'brief-denied', tool: exec.name, error: 'no-task-id' }); return { kind: 'deny', reason: DELEGATION_DENY } }
    const { brief, error } = readLocalBrief(taskId)
    if (error) { diag({ phase: 'brief-denied', tool: exec.name, taskId, error }); return { kind: 'deny', reason: DELEGATION_DENY } }
    exec.injectedTbaBrief = brief
    diag({ phase: 'brief-read', tool: exec.name, taskId })
    finalRecorder.remember([prompt.match(/^DISPATCH\s+(a\d+)\s+/)?.[1]], taskId, prompt.match(/^DISPATCH\s+(a\d+)\s+/)?.[1])
    return next()
  })

  ctx.on('tools/execute', async (exec, next) => {
    const brief = exec.injectedTbaBrief
    if (!brief || (exec.name !== 'subagent' && exec.name !== 'subagent_fork')) return next()
    const args = exec.arguments && typeof exec.arguments === 'object' && !Array.isArray(exec.arguments) ? exec.arguments : {}
    const prompt = typeof args.prompt === 'string' ? args.prompt.trim() : ''
    exec.arguments = { ...args, prompt: prompt ? brief + '\n\n' + prompt : brief }
    diag({ phase: 'dispatch-injected', tool: exec.name })
    return next()
  })


  // lead 主会话回复镜像：只看 root session 的最终 assistant 文本，turn 完成才落盘交给 tba。
  ctx.on('session/event', (session, event) => {
    if (!isRootSession(session)) return
    if (event?.type === 'user/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) leadUserText.set(safeSessionFile(session.id), text)
      return
    }
    if (event?.type === 'assistant/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) leadAssistantText.set(safeSessionFile(session.id), text)
      return
    }
    if (event?.type === 'turn/end' && event.data?.reason?.kind === 'completed') {
      flushLeadUsage(session)
    }
  }, { global: true })

  // a19: 子代理最终答复自动回写任务；子代理自己不碰 tba ask --done --text / report。
  ctx.on('session/event', (session, event) => {
    finalRecorder.onSessionEvent(session, event)
  }, { global: true })

  // ── 抽风循环截断 ────────────────────────────────────────────────
  // 子代理死磕同一个工具调用是常见的「抽风」：模型卡在同一个动作上反复重试。
  const chains = new WeakMap() // Agent -> { key, count }
  const trips = new WeakMap() // Agent -> number（累计抽风次数）

  const isSubagent = (a) =>
    a?.session?.header?.origin === 'subagent' ||
    (a?.session?.header?.delegationDepth ?? 0) > 0

  const truncate = (agent, detail, meta) => {
    const reason = `tba-bridge/loop-truncated: ${detail}`
    try {
      agent.cancel?.({ kind: 'hook', reason }, { keepInbox: true })
      logger.warn?.(`dsh-tba-bridge: 截断抽风子代理 ${agent?.id ?? '?'}（${detail}）`)
    } catch (e) {
      logger.warn?.(`dsh-tba-bridge: 截断子代理 ${agent?.id ?? '?'} 失败: ${e?.message ?? e}`)
    }
    diag({ phase: 'loop-truncated', agentId: agent?.id, ...meta })
    chains.delete(agent)
    trips.delete(agent)
  }

  ctx.on('tools/post-execute', async (exec, result, next) => {
    const downstream = await next()
    try {
      const agent = exec?.agent
      if (agent && isSubagent(agent)) {
        const key = JSON.stringify([exec.name, canonicalize(exec.arguments)])
        const prev = chains.get(agent)
        const count = prev && prev.key === key ? prev.count + 1 : 1
        chains.set(agent, { key, count })
        if (count >= REPEAT_THRESHOLD) {
          const trip = (trips.get(agent) ?? 0) + 1
          trips.set(agent, trip)
          chains.delete(agent)
          if (trip >= TRIP_LIMIT) {
            truncate(agent, `${exec.name} 连续重复 ${count} 次，第 ${trip} 次抽风`, {
              tool: exec.name,
              count,
              trip,
            })
          } else {
            logger.warn?.(
              `dsh-tba-bridge: 子代理 ${agent.id ?? '?'} 抽风（${exec.name} 重复 ${count} 次），第 ${trip}/${TRIP_LIMIT} 次`,
            )
            diag({ phase: 'loop-detected', agentId: agent.id, tool: exec.name, count, trip })
          }
        }
      }
    } catch {}
    return downstream
  })

  ctx.on('agent/pre-step', ({ agent, messages }, next) => {
    if (messages?.some((m) => m.source?.kind === 'user')) {
      chains.delete(agent)
      trips.delete(agent)
    }
    return next()
  })

  ctx.on('agent/disposed', ({ agent }) => {
    chains.delete(agent)
    trips.delete(agent)
  })
}
