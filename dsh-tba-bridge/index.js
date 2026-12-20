/**
 * dsh-tba-bridge — 通过 HTTP POST /tba-bridge/wake 唤醒 DSH 会话；/tba-bridge/clear 固定模板截断。
 *
 * tba（用户回复 / task-ready）POST JSON 到本插件注册的 exact route：
 *   → token + loopback 校验
 *   → deliver(sessionId)：活体 agent.steer；已回收子代理走 subagents cold-resume
 *   → 两条都失败才 fallback 给活跃 root，文案按 kind 区分
 *
 *
 * smsg(from,botid,msg) 只作为子代理 → lead 的内部协调载荷：bridge 不把正文写进
 * lead note / #print，也不直接 POST 到聊天；子代理最后一答只落内部协调事件，
 * 不调用 deliverOne / replyFn 的用户投递分支。harness 的 settlement notice 保留给 lead。
 * 用户可见侧只保留 lead/root 自己的 final（root turn/end 的 print POST）。
 * from=来源群/用户号；botid=Koishi bot key "<platform>:<selfId>"，platform 即平台语义。
 * msg 原样保留 [pic=<hash>.<jpg/png/gif>] / [video=<name>] / [audio=<name>] 标记。
 *
 * @module index.js
 */

import { mkdirSync, writeFileSync, appendFileSync, existsSync, readFileSync, readdirSync, chmodSync, lstatSync, realpathSync } from 'node:fs'
import { basename, delimiter, dirname, join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { homedir } from 'node:os'
import { randomUUID } from 'node:crypto'
import { spawn, spawnSync } from 'node:child_process'

// tba 的数据根：本地数据在 tba exe 同目录的 data\。
// 用 TBA_DATA_DIR 指向该目录；缺省回落到用户目录下的 tba\data
// （与 tba config.rs 的回落一致）。
function tbaDataDir() {
  if (process.env.TBA_DATA_DIR) return resolve(process.env.TBA_DATA_DIR)
  return join(homedir(), 'tba', 'data')
}

// 工作区是否已用 tba create 配置：向上找 .tba/project 的非空绑定。
// 与 Rust read_project_binding 同一规则；没有绑定时会话/dispatch 不碰 Teambition。
export function tbaProjectBinding(cwd) {
  let dir
  try { dir = resolve(String(cwd ?? '').trim() || process.cwd()) } catch { return '' }
  for (;;) {
    try {
      const raw = readFileSync(join(dir, '.tba', 'project'), 'utf8')
      const id = raw.split(/\r?\n/).map((line) => line.trim()).find((line) => line && !line.startsWith('#'))
      if (id) return id
    } catch {}
    const parent = dirname(dir)
    if (!parent || parent === dir) break
    dir = parent
  }
  return ''
}

// tba 模式预设的会话：DSH 的 SessionHeader.agentPreset 是权威字段；
// 兼容旧 meta / header.meta / 顶层写法。只认显式标记，避免误伤普通会话。
export function agentPresetOfSession(session) {
  return String(
    session?.meta?.agentPreset
    ?? session?.header?.meta?.agentPreset
    ?? session?.header?.agentPreset
    ?? session?.agentPreset
    ?? ''
  ).trim()
}

export function isTbaModeSession(session, config = {}) {
  if (isSubagentSession(session)) return false
  const preset = agentPresetOfSession(session)
  const expected = String(config?.leadAgentPreset ?? 'tbaptc').trim() || 'tbaptc'
  return preset === expected || preset.toLowerCase().includes('tba')
}

export function sessionCwd(session) {
  return String(session?.header?.cwd ?? session?.cwd ?? '').trim()
}

// 发送前兜底：tba 模式预设工作区缺 .tba 时先跑一次 tba refresh。
// 同步等待，保证消息进 inbox 之前绑定/AGENTS.md 已就绪；失败只记诊断，不阻断投递。
export function ensureTbaRefresh(session, config = {}, diag = () => {}) {
  if (!session || isSubagentSession(session)) return false
  if (!isTbaModeSession(session, config)) return false
  const cwd = sessionCwd(session)
  if (!cwd || existsSync(join(cwd, '.tba'))) return false
  try {
    const result = spawnSync('tba', ['refresh'], {
      cwd, windowsHide: true, timeout: 15000, encoding: 'utf8',
    })
    diag({ phase: 'tba-refresh', cwd, status: result.status, error: result.error ? String(result.error.message) : '' })
    return result.status === 0
  } catch (error) {
    diag({ phase: 'tba-refresh-failed', cwd, error: String(error?.message ?? error) })
    return false
  }
}

// 每会话入口：检查工作区 AGENTS.md（大小写兼容）的 tba 生成段版本。
// 生成器以 CARGO_PKG_VERSION 同时写 begin/end 两行；tba --version 同源，作为当前版本。
function agentsFilePath(cwd) {
  try {
    for (const entry of readdirSync(cwd, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.toLowerCase() === 'agents.md') return join(cwd, entry.name)
    }
  } catch {}
  return ''
}

export function agentsMarkVersions(cwd) {
  const path = agentsFilePath(cwd)
  if (!path) return { begin: '', end: '' }
  try {
    const text = readFileSync(path, 'utf8')
    return {
      begin: text.match(/<!--\s*tba:begin\s+v([^\s>]+)\s*-->/i)?.[1] ?? '',
      end: text.match(/<!--\s*tba:end\s+v([^\s>]+)\s*-->/i)?.[1] ?? '',
    }
  } catch {
    return { begin: '', end: '' }
  }
}

export function agentsMarkMatches(marks, version) {
  return !!version && marks?.begin === version && marks?.end === version
}

function tbaGeneratorVersion() {
  try {
    const result = spawnSync('tba', ['--version'], {
      windowsHide: true, timeout: 5000, encoding: 'utf8',
    })
    const out = String(result.stdout ?? '') + String(result.stderr ?? '')
    return out.match(/\btba(?:-cli)?\s+v?(\d+(?:\.\d+)+)/i)?.[1] ?? ''
  } catch {
    return ''
  }
}

// tba 模式预设的每次会话入口：版本不符才 refresh，绝不碰 .tba 绑定。
export function ensureAgentsMarkCurrent(session, config = {}, diag = () => {}) {
  if (!session || isSubagentSession(session) || !isTbaModeSession(session, config)) return false
  const cwd = sessionCwd(session)
  if (!cwd) return false
  const current = tbaGeneratorVersion()
  if (!current) {
    diag({ phase: 'tba-agents-version-unknown', cwd })
    return false
  }
  const marks = agentsMarkVersions(cwd)
  if (agentsMarkMatches(marks, current)) return false
  try {
    const result = spawnSync('tba', ['refresh'], {
      cwd, windowsHide: true, timeout: 15000, encoding: 'utf8',
    })
    diag({ phase: 'tba-agents-refresh', cwd,
      from: marks.begin + '/' + marks.end, to: current,
      status: result.status, error: result.error ? String(result.error.message) : '' })
    return result.status === 0
  } catch (error) {
    diag({ phase: 'tba-agents-refresh-failed', cwd, error: String(error?.message ?? error) })
    return false
  }
}

// 等价 defineTool：返回 registry-ready 定义，避免 preset 目录额外依赖 dsh-tools。
function defineTool(options) {
  const required = Array.isArray(options.parameters?.required) ? options.parameters.required : []
  return {
    name: options.name,
    description: options.description,
    parameters: options.parameters,
    output: options.output,
    ...(options.presentCall ? { presentCall: options.presentCall } : {}),
    async execute(args, exec) {
      for (const key of required) {
        const value = args?.[key]
        if (value === undefined || value === null || String(value).trim() === '') {
          throw new Error(`${options.name}: ${key} is required`)
        }
      }
      return options.execute(args, exec)
    },
  }
}

async function resolveToolCwd(ctx, exec) {
  try {
    if (typeof ctx?.workingDirectory?.ensure === 'function') {
      const cwd = await ctx.workingDirectory.ensure(exec?.agent, exec?.signal)
      if (typeof cwd === 'string' && cwd) return cwd
    }
  } catch {}
  const session = exec?.agent?.session
  const fromSession = session?.header?.cwd ?? session?.cwd
  if (typeof fromSession === 'string' && fromSession) return fromSession
  return process.cwd()
}

// leadN 会话工作目录：只允许 allowlist 根，canonicalize 后拒绝 junction/reparse。
export function normalizeModelSelection(value) {
  const provider = String(value?.provider ?? '').trim()
  const model = String(value?.model ?? '').trim()
  if (!provider || !model) return null
  const selection = { provider, model }
  const effort = value?.reasoningEffort ?? value?.effort
  if (typeof effort === 'string' && effort.trim()) selection.reasoningEffort = effort.trim()
  return selection
}

// 最近的完整 model/selection 事件就是该会话后续步骤使用的路由。
export function modelSelectionFromEvents(events) {
  const list = Array.isArray(events) ? events : []
  for (let i = list.length - 1; i >= 0; i -= 1) {
    const selection = normalizeModelSelection(list[i]?.type === 'model/selection' ? list[i]?.data : null)
    if (selection) return selection
  }
  return null
}

// Schemastery volatile 字段在运行时是一个带 get() 的稳定引用；设置页写入后
// 同一个引用会更新。普通对象/测试桩保持原样，避免调用方关心两种形态。
export function plainConfigValue(value) {
  if (value && typeof value.get === 'function') return plainConfigValue(value.get())
  if (Array.isArray(value)) return value.map(plainConfigValue)
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).map(([key, child]) => [key, plainConfigValue(child)]))
  }
  return value
}

// 从 DSH 设置里取模型；未提供就不注入模型，绝不从当前会话/历史/default 兜底。
// 新版设置页写九个 primitive volatile 字段（含 tbaptc_local 自选模型）；旧嵌套对象仅作读取兼容。
export function configuredModelOptions(config, key) {
  const prefix = key === 'wakeModel' ? 'wake' : key === 'localModel' ? 'local' : 'dispatch'
  const flat = normalizeModelSelection({
    provider: plainConfigValue(config?.[`${prefix}Provider`]),
    model: plainConfigValue(config?.[`${prefix}ModelId`]),
    reasoningEffort: plainConfigValue(config?.[`${prefix}Effort`]),
  })
  if (flat) return flat
  const legacy = normalizeModelSelection(plainConfigValue(config?.[key]))
  return legacy ? { ...legacy } : undefined
}

// 派活模型按显式预设选择：tbaptc_local 用「自选模型」，其它预设仍用派活模型。
export function dispatchModelKey(presetId = '') {
  return String(presetId || '').trim() === 'tbaptc_local' ? 'localModel' : 'dispatchModel'
}

export function dispatchAgentOptions(config, presetId = '') {
  return configuredModelOptions(config, dispatchModelKey(presetId)) || undefined
}

// 设置页 GET 的完整值：primitive volatile 字段是写入权威，嵌套对象只供兼容读取。
export const SETTING_KEYS = ['wakeProvider', 'wakeModelId', 'wakeEffort', 'dispatchProvider', 'dispatchModelId', 'dispatchEffort', 'localProvider', 'localModelId', 'localEffort']
export function settingValuesFromConfig(current) {
  const source = plainConfigValue(current) ?? {}
  const values = Object.fromEntries(SETTING_KEYS.map((key) => [key, typeof source[key] === 'string' ? source[key] : '']))
  for (const key of ['wakeModel', 'dispatchModel', 'localModel']) {
    const selection = configuredModelOptions(source, key)
    if (selection) values[key] = { provider: selection.provider, model: selection.model }
  }
  return values
}

// 把 DSH llm 注册表读到的 provider/model 拍平成设置页选项；失败按 provider 单独回报。
export function normalizeAvailableModels(entries = []) {
  const models = []
  const failures = []
  const seen = new Set()
  const sep = String.fromCharCode(0)
  for (const entry of Array.isArray(entries) ? entries : []) {
    const provider = String(entry?.provider ?? '').trim()
    if (!provider) continue
    if (entry?.error !== undefined) {
      failures.push({ provider, message: String(entry.error) })
      continue
    }
    const model = String(entry?.model ?? entry?.id ?? '').trim()
    if (!model) continue
    const key = provider + sep + model
    if (seen.has(key)) continue
    seen.add(key)
    const name = String(entry?.name ?? '').trim()
    const row = { provider, model, label: provider + '/' + model }
    if (name) row.name = name
    models.push(row)
  }
  return { models, failures }
}

// 与 DSH GUI 的模型目录同源：llm.listProviders() + llm.listModels(provider.id)。
// 单独 provider 失败不拖累其它 provider，界面按 failures 展示。
export async function listAvailableModels(ctx, diag = () => {}) {
  const scopes = [ctx, ctx?.root]
  let llm
  for (const scope of scopes) {
    try { llm = scope?.llm ?? scope?.get?.('llm') } catch {}
    if (llm) break
  }
  if (!llm || typeof llm.listProviders !== 'function' || typeof llm.listModels !== 'function') {
    throw new Error('DSH llm service unavailable')
  }
  const providers = llm.listProviders() ?? []
  const entries = []
  for (const provider of providers) {
    const id = String(provider?.id ?? '').trim()
    if (!id) continue
    try {
      const models = (await llm.listModels(id)) ?? []
      for (const model of models) {
        entries.push({ provider: id, model: model?.id, name: model?.name })
      }
    } catch (error) {
      entries.push({ provider: id, error: String(error?.message ?? error) })
    }
  }
  const catalog = normalizeAvailableModels(entries)
  diag({ phase: 'models-listed', providers: providers.length,
    models: catalog.models.length, failures: catalog.failures.length })
  return catalog
}

// 设置页下拉写入：provider/model 来自 DSH catalog；推理强度固定默认（空串）。
// primitive volatile 字段是 DSH 设置服务的写入通道，嵌套对象同步保留 wakeModel/dispatchModel/localModel。
export function modelSelectionPatch(kind, selection) {
  const prefix = kind === 'wake' ? 'wake' : kind === 'local' ? 'local' : 'dispatch'
  const provider = String(selection?.provider ?? '').trim()
  const model = String(selection?.model ?? '').trim()
  if (!provider || !model) return null
  const patch = {}
  patch[prefix + 'Provider'] = provider
  patch[prefix + 'ModelId'] = model
  patch[prefix + 'Effort'] = ''
  patch[prefix + 'Model'] = { provider, model, reasoningEffort: '' }
  return patch
}

export function resolveLeadAgentOptions(ctx, config = {}, cwd = '', diag = () => {}, presetId = '') {
  const base = config && typeof config === 'object' ? { ...(config.agentOptions ?? {}) } : {}
  // 模型只由预设对应的设置决定；agentOptions 里的模型字段不算配置来源。
  delete base.provider
  delete base.model
  delete base.reasoningEffort
  delete base.effort
  // tbaptc_local 的唤醒走「自选模型」；其余预设（含 tbaptc）保持 wakeModel 不变。
  const modelKey = String(presetId ?? '').trim() === 'tbaptc_local' ? 'localModel' : 'wakeModel'
  const selection = configuredModelOptions(config, modelKey)
  diag({ phase: 'lead-agent-options', source: selection ? `config:${modelKey}` : 'none',
    provider: selection?.provider ?? '', model: selection?.model ?? '' })
  return selection ? { ...base, ...selection } : base
}

export async function resolveLeadPreset(ctx, id = 'tbaptc') {
  const presetId = String(id || 'tbaptc').trim() || 'tbaptc'
  const presets = ctx.get?.('agentPresets') ?? ctx.agentPresets
  if (!presets?.resolve || !presets?.mount) return { agentPreset: presetId, setup: undefined }
  const resolved = await presets.resolve(presetId)
  const agentPreset = String(resolved?.id ?? presetId)
  return {
    agentPreset,
    setup: async (agentCtx) => { await presets.mount(agentCtx, agentPreset) },
  }
}

export function leadSessionTitle(n, project, cwd) {
  const label = String(project ?? '').trim() || basename(String(cwd ?? '').trim())
  return `lead${n} - ${label}`
}

export async function placeLeadSession(ctx, session, cwd, title, diag = () => {}) {
  const sid = String(session?.id ?? '')
  if (!sid) return
  const registry = ctx.get?.('workspaceRegistry') ?? ctx.workspaceRegistry
  try {
    if (registry?.resolveByPath) {
      let workspace = await registry.resolveByPath(cwd)
      if (!workspace && registry.create) workspace = await registry.create(cwd)
      if (workspace?.attachSession) await workspace.attachSession(sid)
      diag({ phase: 'lead-session-attached', sessionId: sid, cwd, workspaceId: workspace?.id ?? '' })
    }
  } catch (error) {
    diag({ phase: 'lead-session-attach-failed', sessionId: sid, cwd, error: String(error?.message ?? error) })
  }
  const titles = ctx.get?.('sessionTitle') ?? ctx.sessionTitle
  try {
    if (titles?.rename) {
      titles.rename(session, title)
      diag({ phase: 'lead-session-renamed', sessionId: sid, title })
    }
  } catch (error) {
    diag({ phase: 'lead-session-rename-failed', sessionId: sid, title, error: String(error?.message ?? error) })
  }
}

export function leadRootsFromConfig(config = {}) {
  const env = process.env.TBA_LEAD_ROOTS || process.env.DSH_TBA_LEAD_ROOTS || ''
  const roots = env.split(delimiter).map((root) => root.trim()).filter(Boolean)
  if (roots.length) return roots
  return config.leadRoots || ['D:\\dev']
}

export function resolveLeadCwd(input, roots = ['D:\\dev']) {
  if (typeof input !== 'string' || input.trim() === '') throw new Error('cwd required')
  const target = resolve(input.trim())
  const norm = (p) => p.replace(/[\\/]+$/, '').toLowerCase()
  const allowed = roots.map((root) => resolve(root))
  const inside = (p) => allowed.some((root) => norm(p) === norm(root) || norm(p).startsWith(norm(root) + '\\') || norm(p).startsWith(norm(root) + '/'))
  if (!inside(target)) throw new Error('cwd outside allowlist')
  let probe = target
  while (!existsSync(probe)) {
    const parent = dirname(probe)
    if (parent === probe) throw new Error('cwd parent missing')
    probe = parent
  }
  if (lstatSync(probe).isSymbolicLink()) throw new Error('cwd symlink refused')
  const canonicalProbe = realpathSync.native(probe)
  if (!inside(canonicalProbe)) throw new Error('cwd outside allowlist')
  if (!existsSync(target)) mkdirSync(target, { recursive: true })
  const canonical = realpathSync.native(target)
  if (!inside(canonical) || norm(canonical) !== norm(target)) throw new Error('cwd reparse refused')
  return canonical
}

// DSH 的图片表示（Markdown/resource URI）不暴露给 agent；在 bridge 出口统一转成
// mortis-memory 认识的 [pic=<绝对路径>]，本地绝对路径/绝对 URI 直接保留。
export function convertDshImages(text, cwd = process.cwd()) {
  if (typeof text !== 'string' || !text) return text
  const PREFIX = 'dsh-resource://file/'
  const decode = (raw) => {
    try { return raw.split('/').map((part) => decodeURIComponent(part).replace(/%3A/gi, ':')).join('/') }
    catch { return '' }
  }
  const absolutePath = (uri) => {
    if (!uri.startsWith(PREFIX)) return ''
    const rest = uri.slice(PREFIX.length)
    const raw = rest.startsWith('absolute/')
      ? rest.slice('absolute/'.length)
      : rest.match(/^session\/[^/]+\/(.*)$/)?.[1] ?? ''
    if (!raw) return ''
    let decoded = decode(raw)
    if (!decoded) return ''
    if (/^[A-Za-z]:\//.test(decoded)) decoded = decoded.replace(/\//g, '\\')
    if (/^[A-Za-z]:[\\/]/.test(decoded) || decoded.startsWith('/') || decoded.startsWith('\\\\')) return decoded
    return join(cwd, ...decoded.split('/'))
  }
  const RE = /!\[[^\]]*\]\(\s*(dsh-resource:\/\/file\/[^)\s]+)\s*\)|(dsh-resource:\/\/file\/[^\s)]+)/g
  return text.replace(RE, (full, mdUri, bareUri) => {
    const abs = absolutePath(mdUri || bareUri || '')
    return abs ? `[pic=${abs}]` : full
  })
}

// smsg(from,botid,msg) 契约解析器。
// from：来源群号/用户号（对应 Koishi MessageFrame.from）；botid：<platform>:<selfId>。
// msg：第三个逗号到末尾反括号之间的正文，媒体标记保持原样。
// 只取成对右括号，msg 里可含普通括号；from/botid 不允许逗号或括号。
export function parseSmsg(text) {
  if (typeof text !== 'string') return null
  const start = text.indexOf('smsg(')
  if (start < 0) return null
  const open = start + 'smsg('.length - 1
  let depth = 0
  let close = -1
  for (let i = open; i < text.length; i += 1) {
    const ch = text[i]
    if (ch === '(') depth += 1
    else if (ch === ')') {
      depth -= 1
      if (depth === 0) { close = i; break }
    }
  }
  if (close < 0) return null
  const inside = text.slice(open + 1, close)
  const c1 = inside.indexOf(',')
  const c2 = c1 < 0 ? -1 : inside.indexOf(',', c1 + 1)
  if (c1 <= 0 || c2 <= c1 + 1 || c2 === inside.length - 1) return null
  const from = inside.slice(0, c1).trim()
  const botid = inside.slice(c1 + 1, c2).trim()
  const msg = inside.slice(c2 + 1).trim()
  if (!from || !botid || !msg) return null
  if (/[(),]/.test(from) || /[(),]/.test(botid)) return null
  const smsg = `smsg(${from},${botid},${msg})`
  return { from, botid, msg, smsg, platform: platformFromBotId(botid) }
}

// botid 用 Koishi 的 "<platform>:<selfId>" 形式承载平台信息；别名归一到 tba 平台代号。
export function platformFromBotId(botid) {
  const raw = String(botid ?? '').split(':', 1)[0].trim().toLowerCase()
  if (['qq', 'llonebot', 'onebot', 'cqhttp'].includes(raw)) return 'qq'
  if (['tg', 'telegram'].includes(raw)) return 'tg'
  if (raw === 'discord') return 'discord'
  return raw
}

// dsh-llm 的 createUserMessage 只是：{...input, role:'user', id: randomUUID()}
// + structuredClone + deepFreeze。link 包解析不到 @deepseek-ai/dsh-llm（只对 host
// bundle 内的 dsh-ops 可见），所以这里手工构造等价结构，绕开模块解析。
// agent.send(message, target, wakeup) 直接 splice 进 inbox，不校验 brand symbol。
export function allowWakeFallback(payload) {
  return payload?.strictSession !== true
}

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
  // tba 模式预设会话：发送前确认工作区 .tba 存在，缺失先 tba refresh。
  try { ensureTbaRefresh(agents?.get?.(sessionId)?.session, {}, diag) } catch {}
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

// subagent prompt 第一行是 `DISPATCH aN <task_id>`；简报由 mortis-memory
// 写到本地 data/briefs/<task_id>.md，bridge 按 task_id 直接读这个文件注入。
// Teambition 备注回归纯报告槽，bridge 不再读备注当简报。
function parseDispatchTaskId(prompt) {
  const text = typeof prompt === 'string' ? prompt.trim() : ''
  const m = text.match(/^DISPATCH\s+a\d+\s+([^\s]+)/)
  return m ? m[1] : ''
}

// 设置页入口不可见时的可靠后备：/tba model 直接写 profile，配置仍持久。
export function parseModelSettingCommand(rawInput) {
  const parts = String(rawInput ?? '').trim().split(/\s+/).filter(Boolean)
  if (parts[0] !== 'model') return null
  const [, kind, provider, model, effort] = parts
  if ((kind !== 'wake' && kind !== 'dispatch' && kind !== 'local') || !provider || !model) return null
  return {
    kind,
    values: {
      [`${kind}Provider`]: provider,
      [`${kind}ModelId`]: model,
      [`${kind}Effort`]: effort ?? '',
    },
    summary: { provider, model },
  }
}

// 取一个二级小节正文（到下一个二级标题为止）。
function sectionAfter(text, heading) {
  const marker = text.indexOf(heading)
  if (marker < 0) return ''
  const nl = text.indexOf('\n', marker)
  if (nl < 0) return ''
  const from = nl + 1
  const rest = text.slice(from)
  const next = rest.search(/\n## /)
  const end = next < 0 ? text.length : from + next
  return text.slice(from, end).trim()
}

// bridge 注入的简报只保留任务正文；聊天代理的 persona/历史小节必须一并保留。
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
  if (!body) body = text.replace(/\n通用能力，用到才读正文（[^\n]*）\n(?:- [^\n]*\n)*/, '\n')
  // 若正文被 # 项目/你的职责 截断，persona/history 仍要随 prompt 注入聊天 subagent。
  const persona = sectionAfter(text, '## 角色设定')
  if (persona && !body.includes(persona)) body = body ? body + '\n\n## 角色设定\n' + persona : '## 角色设定\n' + persona
  const history = sectionAfter(text, '## 最近聊天记录')
  if (history && !body.includes(history)) body = body ? body + '\n\n## 最近聊天记录\n' + history : '## 最近聊天记录\n' + history
  return body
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

// a28/mortis sink wake：briefPath 是 write_local_brief 的绝对路径，localId 就是
// data/briefs/<localId>.md 的 task_id。只从 basename 回落，拒绝任意路径读取。
function readDispatchBrief(payload) {
  const localId = String(payload?.localId ?? payload?.taskId ?? '').trim()
  const safe = localId.replace(/[^A-Za-z0-9._-]/g, '_')
  const candidates = []
  const briefPath = typeof payload?.briefPath === 'string' ? payload.briefPath.trim() : ''
  if (briefPath) candidates.push(join(tbaDataDir(), 'briefs', basename(briefPath)))
  if (safe) candidates.push(join(tbaDataDir(), 'briefs', `${safe}.md`))
  for (const path of candidates) {
    try {
      const full = readFileSync(path, 'utf8').trim()
      if (!full) continue
      const brief = compactBrief(full)
      if (brief) return { brief, localId: safe || localId }
    } catch {}
  }
  return { error: 'brief unavailable', localId: safe || localId }
}

// mortis 文件缺失时仍按 payload 原文激活；不依赖 mortis(51403/51404)。
export function resolveWakeBrief(payload, isChat, tag, localId, title) {
  const local = readDispatchBrief(payload)
  if (local.brief) return local.brief
  const text = typeof payload?.text === 'string' ? payload.text.trim() : ''
  const body = text || title || localId
  return isChat ? body + CHAT_BRIEF_RULES : `DISPATCH ${tag} ${localId}\n\n${body}`
}


const leadAssistantText = new Map()
const leadUserText = new Map()

// lead note 出口改成 append-only outbox：每轮终答都是独立条目，后续轮次不得覆盖前一条。
// 落盘文件与 tba data 同目录；mortis-memory 重启后按自己的持久水位用 since=<seq> 续传。
const LEAD_NOTE_OUTBOX_FILE = 'lead-note-outbox.jsonl'

export function leadNoteOutboxPath() {
  return join(tbaDataDir(), LEAD_NOTE_OUTBOX_FILE)
}

function readLeadNoteOutboxFile(path) {
  const state = new Map()
  if (!existsSync(path)) return state
  let text = ''
  try { text = readFileSync(path, 'utf8') } catch { return state }
  for (const line of text.split(/\r?\n/)) {
    if (!line.trim()) continue
    let item
    try { item = JSON.parse(line) } catch { continue }
    const sid = String(item?.sessionId ?? '').trim()
    const seq = Number(item?.seq)
    const updatedAt = Number(item?.updatedAt)
    const note = String(item?.note ?? '')
    if (!sid || !Number.isSafeInteger(seq) || seq <= 0 || !note) continue
    const key = safeSessionFile(sid)
    const row = state.get(key) ?? { seq: 0, entries: [] }
    if (row.entries.some((entry) => entry.seq === seq)) continue
    row.entries.push({
      sessionId: sid,
      seq,
      updatedAt: Number.isFinite(updatedAt) && updatedAt > 0 ? updatedAt : seq,
      note,
    })
    if (seq > row.seq) row.seq = seq
    state.set(key, row)
  }
  for (const row of state.values()) row.entries.sort((a, b) => a.seq - b.seq)
  return state
}

export function createLeadNoteOutbox({ path = leadNoteOutboxPath(), now = () => Date.now() } = {}) {
  mkdirSync(dirname(path), { recursive: true })
  const state = readLeadNoteOutboxFile(path)
  const rowFor = (sessionId) => {
    const key = safeSessionFile(sessionId)
    const row = state.get(key) ?? { seq: 0, entries: [] }
    state.set(key, row)
    return row
  }
  return {
    path,
    append(sessionId, note) {
      const sid = String(sessionId ?? '').trim()
      const text = String(note ?? '')
      if (!sid || !text) return null
      const row = rowFor(sid)
      const previous = row.entries[row.entries.length - 1]
      const seq = row.seq + 1
      const wall = Math.floor(Number(now()) || Date.now())
      const updatedAt = Math.max(wall, Number(previous?.updatedAt ?? 0) + 1)
      const entry = { sessionId: sid, seq, updatedAt, note: text }
      appendFileSync(path, JSON.stringify(entry) + '\n')
      row.seq = seq
      row.entries.push(entry)
      return entry
    },
    latest(sessionId) {
      const row = rowFor(sessionId)
      return row.entries[row.entries.length - 1] ?? null
    },
    since(sessionId, seq) {
      const after = Number.isSafeInteger(seq) && seq > 0 ? seq : 0
      return rowFor(sessionId).entries.filter((entry) => entry.seq > after)
    },
  }
}

let leadNoteOutboxInstance = null
function leadNoteOutboxStore() {
  if (!leadNoteOutboxInstance) leadNoteOutboxInstance = createLeadNoteOutbox()
  return leadNoteOutboxInstance
}

function setLeadNoteMirror(sessionId, note) {
  try {
    return leadNoteOutboxStore().append(sessionId, note)
  } catch {
    return null
  }
}

function latestLeadNoteText(sessionId) {
  try {
    return leadNoteOutboxStore().latest(sessionId)?.note ?? ''
  } catch {
    return ''
  }
}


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

// 严格版：只沿 parentSession 找根，找不到就返回空。派活必须用它，
// 绝不靠「同 cwd 任意 root」兜底，否则跨会话派活会绑到别的会话。
function strictRootSessionId(session, agents) {
  if (!session) return ''
  if (isRootSession(session)) return String(session.header?.id ?? session.id ?? '').trim()
  const seen = new Set()
  let cursor = session
  for (let i = 0; i < 8; i += 1) {
    const parentId = cursor?.header?.parentSession ?? cursor?.parentSession
    if (typeof parentId !== 'string' || !parentId.trim() || seen.has(parentId)) break
    seen.add(parentId)
    const parentSession = agents?.get?.(parentId)?.session
    if (!parentSession) break
    if (isRootSession(parentSession)) return String(parentSession.header?.id ?? parentSession.id ?? parentId).trim()
    cursor = parentSession
  }
  return ''
}

// 子代理最终答复只 wake lead：沿 parentSession 找根，找不到再用同 cwd 的活 root。
// root sid 优先，绝不把 child id 写进 wake 目标。
function resolveRootSessionId(session, agents) {
  const strict = strictRootSessionId(session, agents)
  if (strict) return strict
  if (!session) return ''
  const roots = (agents?.list?.() ?? []).filter((a) => a && isRootSession(a.session))
  const cwd = session?.header?.cwd ?? session?.cwd
  const sameCwd = cwd ? roots.find((a) => (a.session?.header?.cwd ?? a.session?.cwd) === cwd) : undefined
  const picked = sameCwd ?? roots[0]
  return String(picked?.session?.header?.id ?? picked?.session?.id ?? picked?.id ?? '').trim()
}

// a19: 子代理只给最终答复，report 类命令与状态回写全由 bridge 兜底。
// dispatch 时记住 aN / session 对应的 task_id；turn/end(completed) 时取最后一条
// assistant 文本，完整按 root sid wake lead；不再跑 tba ask。
// 费用/token 状态行走 usage 字段单独投递，不参与正文截断。
export function capFinalAnswer(text) {
  return String(text ?? '').trim()
}

export function isSubagentSession(session) {
  const h = session?.header ?? {}
  return h.origin === 'subagent' || (h.delegationDepth ?? 0) > 0
}

// 删除 tba ask --done 旧路径：子代理最终答复改成 wake 回 lead。
// payload 仍带 taskId/aN 供 lead 收尾，但投递目标只能是 root sessionId。
export function subagentWakePayload(rec, finalAnswer, usageLine = '') {
  const taskId = String(rec?.taskId ?? '').trim()
  const tag = String(rec?.tag ?? '').trim()
  const ref = [taskId ? `taskId=${taskId}` : '', tag ? `aN=${tag}` : ''].filter(Boolean).join(' ')
  const usage = String(usageLine ?? '').trim()
  const answer = capFinalAnswer(finalAnswer)
  const text = `[子代理完成] ${ref || 'taskId=?'}\n${answer}${usage ? '\n' + usage : ''}`
  return {
    kind: 'subagent-final',
    strictSession: true,
    sessionId: String(rec?.leadSessionId ?? '').trim(),
    source: String(rec?.source ?? '').trim(),
    taskId,
    tag,
    role: tag ? `subagent ${tag}` : 'subagent',
    answer,
    usage,
    text,
  }
}

// print 会话主动 POST：GET /api/lead/print-sessions 找当前会话的 leadN，
// 再把同一 leadN 的所有有效 chatSid 异步 POST 到 /api/message/send。
// 每个目标独立 POST：空 chatSid 跳过、重复 chatSid 去重；失败只写短诊断，
// 不重试、不落队、不回 note/wake。返回 handled=true 时调用方跳过原有 note/wake 分支。
export async function startPrintPost(sessionId, text, {
  fetchImpl = fetch, base = 'http://127.0.0.1:51403', token = bridgeToken(),
  diag = () => {}, timeoutMs = 3000,
} = {}) {
  const sid = String(sessionId ?? '').trim()
  const body = String(text ?? '').trim()
  if (!sid || !body) return { handled: false }
  let sessions
  try {
    const res = await fetchImpl(`${base}/api/lead/print-sessions`, { signal: AbortSignal.timeout(timeoutMs) })
    if (!res?.ok) throw new Error('HTTP ' + res?.status)
    const json = await res.json()
    sessions = Array.isArray(json?.sessions) ? json.sessions : []
  } catch (error) {
    diag({ phase: 'print-post-sessions-failed', sessionId: sid, error: String(error?.message ?? error).slice(0, 160) })
    return { handled: false }
  }
  const exact = sessions.find((row) => String(row?.sessionId ?? '').trim() === sid)
  if (!exact) return { handled: false }
  const leadN = Number(exact?.leadN) || 0
  const rows = leadN > 0 ? sessions.filter((row) => Number(row?.leadN) === leadN) : [exact]
  const seen = new Set()
  const targets = []
  for (const row of rows) {
    const rowSid = String(row?.sessionId ?? '').trim() || sid
    const chatSid = String(row?.chatSid ?? '').trim()
    if (!chatSid) {
      diag({ phase: 'print-post-no-chat-sid', sessionId: rowSid, leadN: Number(row?.leadN) || leadN })
      continue
    }
    if (seen.has(chatSid)) continue
    seen.add(chatSid)
    targets.push({ sessionId: rowSid, chatSid, leadN: Number(row?.leadN) || leadN })
  }
  if (!targets.length) return { handled: true, pending: Promise.resolve(false) }
  const pending = (async () => {
    const results = await Promise.all(targets.map(async (target) => {
      try {
        const res = await fetchImpl(`${base}/api/message/send`, {
          method: 'POST',
          headers: { 'content-type': 'application/json', 'x-tba-bridge-token': String(token ?? '') },
          body: JSON.stringify({ sid: target.chatSid, text: body, to_message_id: '' }),
          signal: AbortSignal.timeout(timeoutMs),
        })
        const json = res?.ok ? await res.json().catch(() => ({})) : {}
        const ok = !!res?.ok && json?.ok !== false
        diag({ phase: ok ? 'print-post-sent' : 'print-post-failed', sessionId: target.sessionId,
          leadN: target.leadN, chatSid: target.chatSid, status: Number(res?.status) || 0, chars: body.length })
        return ok
      } catch (error) {
        diag({ phase: 'print-post-failed', sessionId: target.sessionId, leadN: target.leadN,
          chatSid: target.chatSid, error: String(error?.message ?? error).slice(0, 160) })
        return false
      }
    }))
    return results.every(Boolean)
  })()
  return { handled: true, pending }
}

// wakeFn / rootSessionFor / diag 可注入；子代理最后一答只走内部 wake，不写 print/note。
export function createSubagentFinalRecorder({ wakeFn = async () => false, replyFn = async () => false, diag = () => {}, usageLineFor = () => '', rootSessionFor = () => '', persistPath = join(tbaDataDir(), 'subagent-final-map.json') } = {}) {
  const tasks = new Map()
  const persisted = new Map()
  // final-map 的键必须带 task 所属会话：裸 aN 只查本会话，绝不携带旧 owner。
  const scopedKey = (id, sid) => String(id ?? '').trim() + '@' + String(sid ?? '').trim()
  const rowFor = (row, fallbackId) => {
    const ids = Array.isArray(row?.ids) && row.ids.length
      ? row.ids.map((id) => String(id ?? '').trim()).filter(Boolean)
      : [String(fallbackId ?? '').trim()].filter(Boolean)
    return {
      taskId: String(row?.taskId ?? '').trim(),
      tag: String(row?.tag ?? '').trim(),
      leadSessionId: String(row?.leadSessionId ?? '').trim(),
      source: String(row?.source ?? '').trim(),
      ids,
    }
  }
  const loadPersisted = () => {
    try {
      const rows = JSON.parse(readFileSync(persistPath, 'utf8'))
      for (const [key, row] of Object.entries(rows || {})) {
        const rec = rowFor(row, key)
        for (const id of rec.ids) persisted.set(scopedKey(id, rec.leadSessionId), rec)
      }
    } catch {}
  }
  const savePersisted = () => {
    try {
      const dir = dirname(persistPath)
      if (!existsSync(dir)) mkdirSync(dir, { recursive: true })
      writeFileSync(persistPath, JSON.stringify(Object.fromEntries(persisted)))
    } catch {}
  }
  loadPersisted()
  const drafts = new Map()
  // smsg 主动消息：按 child session 记最后一个显式 smsg(final)，与「最后一句」解耦。
  const smsgs = new Map()
  const written = new Set()
  // 本轮 send_message(relay) 的子代理：last answer 不再自动 wake 给 lead。
  const sentThisTurn = new Set()

  const remember = (ids, taskId, tag = '', leadSessionId = '', source = '') => {
    const id = String(taskId ?? '').trim()
    const sid = String(leadSessionId ?? '').trim()
    if (!id || !sid) return false
    const unique = [...new Set((Array.isArray(ids) ? ids : [ids])
      .map((raw) => String(raw ?? '').trim()).filter(Boolean))]
    const rec = { taskId: id, tag: String(tag ?? '').trim(), leadSessionId: sid, source: String(source ?? '').trim(), ids: unique }
    for (const raw of unique) {
      const key = scopedKey(raw, sid)
      tasks.set(key, rec)
      persisted.set(key, rec)
    }
    savePersisted()
    return true
  }

  const scopedFind = (id, sid) => {
    const key = scopedKey(id, sid)
    return tasks.get(key) || persisted.get(key) || null
  }
  const findById = (id) => {
    if (!id) return null
    return [...tasks.values(), ...persisted.values()].find((rec) => rec.ids.includes(id)) || null
  }
  const find = (...ids) => {
    for (const raw of ids) {
      const hit = findById(String(raw ?? '').trim())
      if (hit) return hit
    }
    return null
  }

  // relay 来源按 DSH 落盘判定，不看助手文本；只标记发起方 session。
  const noteRelay = ({ agent, message }) => {
    const src = message?.source
    if (src?.kind !== 'agent-message' || src?.form !== 'relay') return false
    const sender = String(src.senderSessionId ?? '').trim()
    if (!sender) return false
    sentThisTurn.add(sender)
    return true
  }

  const onSessionEvent = async (session, event) => {
    if (!isSubagentSession(session)) return false
    const key = String(session?.id ?? '').trim()
    if (!key) return false
    let sentRelay = false
    if (event?.type === 'turn/end') {
      sentRelay = sentThisTurn.delete(key)
    }
    if (event?.type === 'assistant/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) {
        drafts.set(key, text)
        const parsed = parseSmsg(text)
        if (parsed) smsgs.set(key, parsed)
      }
      return false
    }
    if (event?.type !== 'turn/end' || event.data?.reason?.kind !== 'completed') return false
    const explicit = smsgs.get(key) ?? null
    smsgs.delete(key)
    const answer = capFinalAnswer(drafts.get(key))
    drafts.delete(key)
    const ownerSid = String(rootSessionFor(session) ?? '').trim()
    const rec = scopedFind(key, ownerSid) || findById(key)
      || scopedFind(session?.name, ownerSid) || scopedFind(session?.header?.name, ownerSid)
    const mark = [key, rec?.taskId ?? '', rec?.leadSessionId ?? '', explicit ? explicit.smsg : answer].join('|')
    const dup = written.has(mark)
    if ((!explicit && !answer) || !rec || dup) {
      diag(rec || explicit
        ? { phase: 'final-answer-skip', sessionId: key, hasAnswer: !!answer, hasSmsg: !!explicit, hasTask: !!rec, duplicate: dup }
        : { phase: 'final-answer-native', sessionId: key })
      return false
    }
    if (written.size > 1000) written.clear()
    written.add(mark)
    const usageLine = String(usageLineFor(key) ?? '').trim()
    // 子代理终答不碰用户可见出口：print POST / note outbox 只属于 lead final。
    // smsg() 只标记子代理内部回传正文；不再写 note、不再外显给 Koishi。
    if (explicit) {
      diag({ phase: 'smsg-internal-only', sessionId: key, tag: rec.tag,
        taskId: rec.taskId, from: explicit.from, botid: explicit.botid, chars: explicit.msg.length })
    }
    // mortis-chat 没有显式 smsg：不再拿最后一句当答复，也不回灌 lead。
    if (rec.source === 'mortis-chat' && !explicit) {
      diag({ phase: 'smsg-missing', sessionId: key, tag: rec.tag, taskId: rec.taskId })
      return false
    }
    if (sentRelay) {
      diag({ phase: 'final-answer-skipped-sendmsg', sessionId: key, tag: rec.tag, taskId: rec.taskId })
      return false
    }
    // dispatch 时记下的 root sid 优先；手动派活没记到再按 parentSession 找根。
    const leadSessionId = rec.leadSessionId || String(rootSessionFor(session) ?? '').trim()
    if (!leadSessionId) {
      diag({ phase: 'final-answer-no-lead', sessionId: key, taskId: rec.taskId })
      return false
    }
    const payload = subagentWakePayload({ ...rec, leadSessionId }, capFinalAnswer(explicit ? explicit.msg : answer), usageLine)
    try {
      const ok = await wakeFn(payload)
      diag({ phase: ok ? 'final-answer-woken' : 'final-answer-wake-failed', sessionId: key, tag: rec.tag,
        taskId: rec.taskId, leadSessionId, chars: payload.answer.length })
      return !!ok
    } catch (error) {
      diag({ phase: 'final-answer-wake-failed', sessionId: key, taskId: rec.taskId, leadSessionId,
        error: String(error?.message ?? error) })
      return false
    }
  }

  return { remember, find, noteRelay, onSessionEvent, tasks, drafts }
}

// lead 会话用量：DSH 投影缓存 tokenUsage.totals -> 与 UI 同款费用/积分，
// 由 tba lead-usage 写进 lead task 备注最后一行。只跟 root 会话走。
// 写的是「本轮增量」不是会话累计总量：按 DSH_SESSION_ID 分别记上次上报快照，
// 本次 = 当前 totals - 该会话上次快照（新会话从 0 起，重启后从 tba data 恢复），各会话互不串账。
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

// lead 编号显示统一为 leadN 格式（lead1/lead2…），不再只输出裸数字。
export function leadUsageLabel(leadN) {
  const n = Number(leadN)
  return Number.isInteger(n) && n > 0 ? `lead${n}` : 'leadN'
}

export function formatLeadUsageLine(usage, leadLabel = 'leadN') {
  if (!usage) return ''
  const total = (usage.uncachedInputTokens || 0) + (usage.cacheReadTokens || 0)
    + (usage.cacheWriteTokens || 0) + (usage.outputTokens || 0)
  if (total === 0) return ''
  const { cost, credits } = formatUsageCost(usage)
  return `${leadLabel} ${formatCompactTokens(total)} ￥${cost}/${credits}`
}

// 每个 DSH_SESSION_ID 独立记一份「上次已上报的累计快照」，落盘到 tba data。
// 新会话没有快照 = 从 0 起；插件重启后从文件恢复，绝不把上一轮累计当本轮用量。
function leadUsageBaselinesPath() {
  return join(tbaDataDir(), 'lead-usage-baselines.json')
}

function usageBuckets(usage) {
  const count = (value) => Number.isFinite(value) && value > 0 ? Math.floor(value) : 0
  return {
    uncachedInputTokens: count(usage?.uncachedInputTokens),
    cacheReadTokens: count(usage?.cacheReadTokens),
    cacheWriteTokens: count(usage?.cacheWriteTokens),
    outputTokens: count(usage?.outputTokens),
  }
}

function loadLeadUsageBaselines() {
  const rows = new Map()
  try {
    const value = JSON.parse(readFileSync(leadUsageBaselinesPath(), 'utf8'))
    for (const [key, row] of Object.entries(value || {})) {
      if (!key || !row || typeof row !== 'object') continue
      rows.set(String(key), usageBuckets(row))
    }
  } catch {}
  return rows
}

function saveLeadUsageBaselines(rows) {
  try {
    const file = leadUsageBaselinesPath()
    mkdirSync(dirname(file), { recursive: true })
    const value = {}
    for (const [key, buckets] of rows) value[key] = usageBuckets(buckets)
    writeFileSync(file, JSON.stringify(value))
  } catch {}
}

// 本轮用量 = 当前累计 - 该会话上次上报累计；快照落盘，重启后从文件续账。
// 缓存回退/重置时增量按 0 兜底，不写负数。返回 null 表示本轮无新增 token。
export function roundUsageForSession(sessionId, totals) {
  if (!totals) return null
  const key = safeSessionFile(sessionId)
  const baselines = loadLeadUsageBaselines()
  const now = usageBuckets(totals)
  const prev = baselines.get(key) ?? usageBuckets(null)
  const delta = {
    uncachedInputTokens: Math.max(0, now.uncachedInputTokens - prev.uncachedInputTokens),
    cacheReadTokens: Math.max(0, now.cacheReadTokens - prev.cacheReadTokens),
    cacheWriteTokens: Math.max(0, now.cacheWriteTokens - prev.cacheWriteTokens),
    outputTokens: Math.max(0, now.outputTokens - prev.outputTokens),
  }
  baselines.set(key, now)
  saveLeadUsageBaselines(baselines)
  const roundTotal = delta.uncachedInputTokens + delta.cacheReadTokens
    + delta.cacheWriteTokens + delta.outputTokens
  return roundTotal > 0 ? delta : null
}

// sessionsDir 只给单测注入；生产走 DSH_PROFILE_DIR 向上找 storages/session_projcache/sessions。
// 读的是「本轮增量」，不是投影缓存里的会话累计总量。
export function readLeadUsageLine(sessionId, sessionsDir, leadLabel = 'leadN') {
  if (!sessionId) return ''
  const dir = sessionsDir ?? projectionSessionsDir()
  const file = join(dir, String(sessionId).replace(/[^A-Za-z0-9._-]/g, '_') + '.json')
  try {
    const v = JSON.parse(readFileSync(file, 'utf8'))
    const totals = v?.record?.rows?.tokenUsage?.val?.totals
    return formatLeadUsageLine(roundUsageForSession(sessionId, totals), leadLabel)
  } catch { return '' }
}

// 本轮会话内容：用户最后一条 + lead 本轮回复。bridge 每轮整段覆盖，不保留旧备注。
export function composeLeadTurnContent(userText, assistantText) {
  const user = String(userText ?? '').trim()
  const answer = String(assistantText ?? '').trim()
  if (user && answer) return `用户：${user}\n\n${answer}`
  return user || answer
}

// 与 src/ops.rs lead_usage_note_body 一致：正文 trim + 单行用量（trim），中间一个换行。
export function composeLeadUsageNote(content, usageLine) {
  let out = String(content ?? '').trim()
  const line = String(usageLine ?? '').trim()
  if (!line) return out
  if (out) out += '\n'
  return out + line
}

export function lastUsageLine(note) {
  const lines = String(note ?? '').split('\n').map((line) => line.trim()).filter(Boolean)
  const last = lines.pop() ?? ''
  return /^lead(?:\d+|N)\s+.*￥/.test(last) ? last : ''
}

// 读取 note 时按当前 session 绑定校正尾部用量行；已解绑 leadN 只删尾行，不动正文。
export function normalizeLeadUsageNote(note, expectedLabel = 'leadN') {
  const text = String(note ?? '')
  if (!text) return ''
  const lines = text.split('\n')
  const last = lines[lines.length - 1]?.trim() ?? ''
  if (!/^lead\d+\s+.*￥/.test(last)) return text
  if (expectedLabel === 'leadN') {
    lines.pop()
    return lines.join('\n').trimEnd()
  }
  const fixed = last.replace(/^lead\d+\b/, expectedLabel)
  if (fixed !== last) lines[lines.length - 1] = fixed
  return lines.join('\n')
}

// 子代理会话用同一套投影缓存/本轮增量口径；只是写回走 ask --done --usage，不再单开命令。
export function readSessionUsageLine(sessionId, sessionsDir) {
  return readLeadUsageLine(sessionId, sessionsDir)
}

// 从 DSH 投影缓存读取下一轮上下文压力；raw state 没有 projectedTokens 时按 token-meter
// wire 公式自算：pressureTokens + surfaceTokens - sampledSurfaceTokens。
export function projectedPressureSnapshot(sessionId, sessionsDir) {
  if (!sessionId) return null
  const dir = sessionsDir ?? projectionSessionsDir()
  const file = join(dir, safeSessionFile(sessionId) + '.json')
  try {
    const v = JSON.parse(readFileSync(file, 'utf8'))
    const cp = v?.record?.rows?.contextPressure?.val
    const window = Number(cp?.contextWindow)
    if (!Number.isFinite(window) || window <= 0) return null
    let projected = Number(cp?.projectedTokens)
    if (!Number.isFinite(projected)) {
      const pressure = Number(cp?.pressureTokens)
      if (!Number.isFinite(pressure)) return null
      const surface = Number(cp?.surfaceTokens ?? 0)
      const sampled = Number(cp?.sampledSurfaceTokens)
      projected = Number.isFinite(sampled) ? pressure + surface - sampled : pressure
    }
    if (!Number.isFinite(projected) || projected <= 0) return null
    return { projected, window, ratio: projected / window }
  } catch {
    return null
  }
}

export function autoCompactDue(snapshot, turns) {
  return !!snapshot
    && Number(turns) >= AUTO_COMPACT_COOLDOWN_TURNS
    && snapshot.ratio >= AUTO_COMPACT_RATIO
}

// 只写 note：会话内容 + 用量行都交给 lead-usage，绝不走 lead-mirror 的「待回复」字段。
export function leadUsageArgs(sessionId, content, usageLine) {
  return ['lead-usage', '--session-id', sessionId, '--content', content, '--usage', usageLine]
}

// unbind 后 tba 会落本地清理记录；DSH 断连时也能在下次刷新时生效。
function cleanedLeadNsForSession(sid) {
  const cleaned = new Set()
  try {
    const rows = JSON.parse(readFileSync(join(tbaDataDir(), 'lead-unbind-cleanups.json'), 'utf8'))
    if (Array.isArray(rows)) {
      for (const row of rows) {
        if (row?.session_id === sid && Number(row.lead_n) > 0) cleaned.add(Number(row.lead_n))
      }
    }
  } catch {}
  return cleaned
}

function leadTaskIdsForSession(sid) {
  const ids = new Set()
  try {
    const path = join(tbaDataDir(), 'lead-sessions', safeSessionFile(sid) + '.tasks.json')
    const value = JSON.parse(readFileSync(path, 'utf8'))
    for (const id of Object.values(value || {})) {
      if (typeof id === 'string' && id.trim()) ids.add(id.trim())
    }
  } catch {}
  return ids
}

// lead 编号：只信 MMKV + tasks.json 的持久绑定。
export async function leadLabelForSession(sid) {
  const cleaned = cleanedLeadNsForSession(sid)
  const localTasks = leadTaskIdsForSession(sid)
  let boundN = 0
  let bindingKnown = false
  try {
    const res = await fetch('http://127.0.0.1:51403/api/lead/binding?sessionId=' + encodeURIComponent(sid), {
      signal: AbortSignal.timeout(1500),
    })
    if (res.ok) {
      const binding = await res.json()
      bindingKnown = true
      const sameTask = !binding?.task_id || localTasks.has(String(binding.task_id).trim())
      if (binding?.session === sid && sameTask && Number(binding.leadN) > 0) {
        boundN = Number(binding.leadN)
      }
    }
  } catch {}
  if (boundN && !cleaned.has(boundN)) return leadUsageLabel(boundN)
  if (bindingKnown) return 'leadN'
  return 'leadN'
}

let mortisDownAt = 0
async function mortisAvailable() {
  const now = Date.now()
  if (now - mortisDownAt < 5000) return false
  try {
    const res = await fetch('http://127.0.0.1:51404/health', { signal: AbortSignal.timeout(500) })
    if (res.ok) return true
  } catch {}
  mortisDownAt = now
  return false
}

// mortis-memory HTTP 51403：tba_sub 工具读 leadN 列表 / 写绑定都走这里。
async function fetchMortisJson(path, init = {}) {
  const res = await fetch('http://127.0.0.1:51403' + path, {
    signal: AbortSignal.timeout(5000),
    ...init,
  })
  if (!res.ok) throw new Error('mortis-memory HTTP ' + res.status)
  return res.json()
}

async function bindLeadInMortis(n, session, cwd, project, taskId) {
  return fetchMortisJson('/api/lead/bind', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ n, session, cwd, project, task_id: taskId }),
  })
}

// 工作区归属匹配：tba .tba/project（或目录名）命中，或 cwd 直接命中。
// 与 tba_sub 工具的 find 规则保持一致，避免两条入口挑到不同 leadN。
export function leadBindingsForCwd(bindings, cwd, project) {
  const list = Array.isArray(bindings) ? bindings : []
  const norm = (s) => String(s ?? '').trim().replace(/[\\/]+$/, '').toLowerCase()
  const p = norm(project)
  const c = norm(cwd)
  return list.filter((b) => Number(b?.n) > 0 && (
    (p && norm(b?.project) === p) || (c && norm(b?.cwd) === c)
  ))
}

// 兼容旧单会话入口：只取第一条匹配绑定；广播走 leadBindingsForCwd。
export function leadBindingForCwd(bindings, cwd, project) {
  return leadBindingsForCwd(bindings, cwd, project)[0] ?? null
}

// wake payload 可以带单个 sessionId，也可以由 bridge 解析出多个订阅目标。
export function wakeSessionIds(payload) {
  const explicit = Array.isArray(payload?.sessionIds) ? payload.sessionIds : []
  const ids = [...explicit, payload?.sessionId]
    .map((id) => String(id ?? '').trim())
    .filter(Boolean)
  return [...new Set(ids)]
}

// 广播目标：优先按 payload.leadN，其次按主 session 的绑定（leadN / cwd+project）取全部匹配项。
// mortis-memory 不可用或无匹配时回退到原始 sessionId，保持旧行为。
export async function resolveWakeSessionIds(payload, ctx, deps = {}) {
  const base = wakeSessionIds(payload)
  if (!base.length) return []
  const diag = deps.diag ?? (() => {})
  const fetchBindings = deps.fetchBindings ?? (() => fetchMortisJson('/api/lead/bindings'))
  let data
  try { data = await fetchBindings() } catch (error) {
    diag({ phase: 'wake-broadcast-bindings-failed', error: String(error?.message ?? error) })
    return base
  }
  const bindings = Array.isArray(data?.bindings) ? data.bindings : []
  const seedSid = String(payload?.sessionId ?? base[0]).trim()
  const seed = bindings.find((b) => String(b?.session ?? '').trim() === seedSid)
  const n = Number(payload?.leadN) || Number(seed?.n) || 0
  const cwd = String(seed?.cwd ?? '').trim()
  const project = String(seed?.project ?? '').trim()
  const matches = Number.isInteger(n) && n > 0
    ? bindings.filter((b) => Number(b?.n) === n)
    : (cwd || project ? leadBindingsForCwd(bindings, cwd, project) : [])
  const ids = [...base]
  for (const b of matches) {
    const sid = String(b?.session ?? '').trim()
    if (sid) ids.push(sid)
  }
  return [...new Set(ids)]
}

// 把一条 wake 投给所有目标 session；全部失败时才走原有 root 兜底。
export function createDeliverOne(ctx, config, diag = () => {}, logger = console, deps = {}) {
  const deliverTo = deps.deliver ?? deliver
  return async (payload) => {
    const kind = ['task-ready', 'mortis-task', 'subagent-final'].includes(payload?.kind) ? payload.kind : 'reply'
    const sessionIds = wakeSessionIds(payload)
    if (!sessionIds.length) { diag({ phase: 'invalid-payload', kind }); return false }
    const agents = ctx?.agents ?? ctx?.get?.('agents')
    if (!agents) { diag({ phase: 'no-agents', kind, sessionIds }); return false }
    const text = wakeText(kind, payload)
    const subagents = ctx?.subagents ?? ctx?.get?.('subagents')
    let delivered = 0
    for (const sessionId of sessionIds) {
      try {
        if (await deliverTo(agents, subagents, sessionId, text, diag)) {
          delivered += 1
          logger.info?.(`dsh-tba-bridge: ${kind} 唤醒 ${sessionId}`)
        }
      } catch (error) {
        diag({ phase: 'deliver-error', kind, sessionId, error: String(error?.message ?? error) })
      }
    }
    if (delivered) return true
    const sessionId = sessionIds[0]
    const askBy = typeof payload?.askBy === 'string' ? payload.askBy.trim() : ''
    if (askBy.startsWith('subagent:')) {
      diag({ phase: 'fallback-root-skipped', kind, sessionId, askBy })
      return false
    }
    if (!allowWakeFallback(payload)) {
      diag({ phase: 'strict-session-not-delivered', kind, sessionId })
      return false
    }
    const roots = (agents.list?.() ?? []).filter((a) => a && a.session?.header?.origin !== 'subagent')
    const agent = roots[0]
    if (!agent) { diag({ phase: 'agent-missing', kind, sessionId }); return false }
    try {
      const msgText = kind === 'task-ready'
        ? `[tba 就绪/会话丢失] taskId=${payload.taskId || '?'}\nrole=${payload.role || '?'}\n${payload.dispatchPath || '?'}\n${text}`
        : kind === 'subagent-final'
          ? `[子代理完成/会话丢失] ${text}`
          : `[tba 回复/会话丢失] ${text}`
      ensureTbaRefresh(agent?.session, config, diag)
      const msg = makeUserMessage(msgText)
      if (typeof agent.steer === 'function') agent.steer(msg)
      else agent.send(msg, 'next-step', true)
      logger.info?.(`dsh-tba-bridge: 回退唤醒主会话 ${agent.id}（${kind}，原会话 ${sessionId} 无法冷恢复）`)
      diag({ phase: 'fallback-root', kind, sessionId, targetId: agent.id })
      return true
    } catch (error) {
      logger.warn?.(`dsh-tba-bridge: 回退注入 ${sessionId} 失败: ${error?.message ?? error}`)
      diag({ phase: 'inject-error', kind, sessionId, error: String(error?.message ?? error) })
      return false
    }
  }
}

// dsh_lead.lua / lead_commands.rs 给 ##N new 新会话注入的旧指令：bridge 内部完成绑定后，
// 只把 "you are lead" 交给 agent，不让 agent 自己调 tba_sub。
export function parseLeadSubInstruction(text) {
  const raw = String(text ?? '').trim()
  const m = raw.match(/^\s*请调用\s+tba_sub\(\{\s*(\d+)\s*\}\)\s*工具完成\s*lead\s*\1\s*订阅绑定[，,]?\s*不要运行\s*tba\s+sub\s*命令[。.]?\s*$/i)
  if (!m) return 0
  const n = Number(m[1])
  return Number.isInteger(n) && n > 0 ? n : 0
}

// 已连接状态下，当前工作区新会话收到首条用户消息时，把对应 leadN 的 sessionID
// 指向当前会话；旧绑定会话仍活跃也照常改绑。当前会话若已绑到别的 leadN
// （##N new 指定过）也不动。
export async function autoBindLeadForSession(session, ctx, deps = {}) {
  if (!isRootSession(session)) return false
  const sid = String(session?.id ?? session?.header?.id ?? '').trim()
  const cwd = String(deps.cwdOf ? deps.cwdOf(session) : sessionCwd(session)).trim()
  if (!sid || !cwd) return false
  const diag = deps.diag ?? (() => {})
  const available = deps.available ?? mortisAvailable
  const fetchBindings = deps.fetchBindings ?? (() => fetchMortisJson('/api/lead/bindings'))
  const bind = deps.bind ?? bindLeadInMortis
  if (!(await available())) { diag({ phase: 'lead-auto-bind-skipped-offline', sessionId: sid, cwd }); return false }
  let data
  try { data = await fetchBindings() } catch (error) {
    diag({ phase: 'lead-auto-bind-bindings-failed', sessionId: sid, error: String(error?.message ?? error) })
    return false
  }
  const bindings = Array.isArray(data?.bindings) ? data.bindings : []
  const project = String(deps.projectOf ? deps.projectOf(cwd) : (tbaProjectBinding(cwd) || basename(cwd))).trim()
  const hit = leadBindingForCwd(bindings, cwd, project)
  if (!hit) return false
  const n = Number(hit.n)
  const boundSession = String(hit.session ?? '').trim()
  if (boundSession === sid) return false
  if (bindings.some((b) => Number(b?.n) > 0 && String(b?.session ?? '').trim() === sid)) return false
  try {
    await bind(n, sid, hit.cwd || cwd, hit.project || project, hit.task_id || '')
    diag({ phase: 'lead-session-auto-bound', leadN: n, sessionId: sid, cwd, from: boundSession })
    return true
  } catch (error) {
    diag({ phase: 'lead-session-auto-bind-failed', leadN: n, sessionId: sid, error: String(error?.message ?? error) })
    return false
  }
}

// ##N new 的旧 wake 指令进来时，bridge 自己按 mortis-memory 的持久绑定完成 leadN 订阅。
// 绑定数据由 mortis-memory 提供；拿不到时退回当前会话 cwd。
export async function bindLeadForNewSession(ctx, config, { sessionId, leadN }, deps = {}) {
  const sid = String(sessionId ?? '').trim()
  const n = Number(leadN)
  if (!sid || !Number.isInteger(n) || n <= 0) return false
  const diag = deps.diag ?? (() => {})
  const fetchBindings = deps.fetchBindings ?? (() => fetchMortisJson('/api/lead/bindings'))
  const bindExplicit = deps.bindExplicit ?? ((args) => bindExplicitLead(ctx, config, args, diag))
  const agents = ctx?.agents ?? ctx?.get?.('agents')
  const session = agents?.get?.(sid)?.session
  let cwd = sessionCwd(session)
  let project = cwd ? (deps.projectOf ? deps.projectOf(cwd) : tbaProjectBinding(cwd) || basename(cwd)) : ''
  let data
  try { data = await fetchBindings() } catch (error) {
    diag({ phase: 'lead-new-bindings-failed', leadN: n, sessionId: sid, error: String(error?.message ?? error) })
  }
  const bindings = Array.isArray(data?.bindings) ? data.bindings : []
  const hit = bindings.find((b) => Number(b?.n) === n && String(b?.session ?? '').trim() === sid)
    || bindings.find((b) => Number(b?.n) === n)
  if (String(hit?.cwd ?? '').trim()) cwd = String(hit.cwd).trim()
  if (String(hit?.project ?? '').trim()) project = String(hit.project).trim()
  if (!cwd) {
    diag({ phase: 'lead-new-no-cwd', leadN: n, sessionId: sid })
    return false
  }
  const outcome = await bindExplicit({ cwd, sessionId: sid, leadN: n, project })
  diag({ phase: outcome.ok ? 'lead-new-instruction-bound' : 'lead-new-instruction-bind-failed',
    leadN: n, sessionId: sid, cwd, text: outcome.text })
  return !!outcome.ok
}

// 创建/复用 leadN 的 DSH 根会话；HTTP /session/create 与 tba_sub 工具共用。
export async function createLeadSession(ctx, config, { cwd, sessionId, leadN, project, agentPreset }, diag = () => {}) {
  const agents = ctx.agents ?? ctx.get?.('agents')
  if (!agents) throw new Error('agents unavailable')
  const sid = String(sessionId || '').trim() || 'lead-' + randomUUID()
  const n = Number(leadN)
  const title = leadSessionTitle(Number.isInteger(n) && n > 0 ? n : '?', String(project ?? '').trim(), cwd)
  const preset = await resolveLeadPreset(ctx, agentPreset || config?.leadAgentPreset || 'tbaptc')
  const agentOptions = await resolveLeadAgentOptions(ctx, config, cwd, diag, preset.agentPreset)
  try {
    let handle
    try { handle = await agents.resume({ resumeSessionId: sid, agentOptions }) } catch {
      handle = await agents.create({
        sessionId: sid,
        agentOptions,
        meta: { cwd, agentPreset: preset.agentPreset },
        setup: preset.setup,
      })
    }
    const finalSid = String(handle?.agent?.session?.id ?? handle?.agent?.id ?? sid)
    await placeLeadSession(ctx, handle?.agent?.session, cwd, title, diag)
    diag({ phase: 'lead-session-created', sessionId: finalSid, cwd, title, agentPreset: preset.agentPreset })
    return finalSid
  } catch (error) {
    diag({ phase: 'lead-session-create-failed', sessionId: sid, cwd, error: String(error?.message ?? error) })
    throw error
  }
}

// 显式 leadN 订阅绑定：tba_sub 工具与 ##N new 的 wake 内部共用同一条路径。
async function bindExplicitLead(ctx, config, { cwd, sessionId, leadN, project }, diag = () => {}) {
  try {
    const sid = await createLeadSession(ctx, config, { cwd, sessionId, leadN, project }, diag)
    await bindLeadInMortis(leadN, sid, cwd, project, '')
    return { ok: true, sessionId: sid, text: `lead${leadN}：已绑定 session=${sid}（cwd=${cwd}）` }
  } catch (error) {
    return { ok: false, text: `绑定失败：${String(error?.message ?? error)}` }
  }
}

async function flushLeadUsage(session, diag = () => {}) {
  const sid = session?.id ?? ''
  const key = safeSessionFile(sid)
  const content = composeLeadTurnContent(leadUserText.get(key), leadAssistantText.get(key))
  leadUserText.delete(key)
  leadAssistantText.delete(key)
  // 旧 note 的用量行只作为兜底：本轮无 token 增量时也要保留带 leadN 的出口。
  const previousLine = lastUsageLine(latestLeadNoteText(sid))
  // lead 编号取持久绑定；已 unbind 的 leadN 会被忽略。
  const label = await leadLabelForSession(sid)
  const line = readLeadUsageLine(sid, undefined, label) || previousLine
  if (!sid || !content || !line) return
  // tba lead-usage 会把 content + 用量行整段覆盖到 lead 任务备注；这里镜像同一段文本。
  setLeadNoteMirror(sid, composeLeadUsageNote(content, line))
  const cwd = session?.header?.cwd ?? session?.cwd
  if (!tbaProjectBinding(cwd)) {
    diag({ phase: 'lead-usage-skipped-no-tba', sid, cwd })
    return
  }
  if (!(await mortisAvailable())) {
    diag({ phase: 'lead-usage-skipped-mortis-down', sid, cwd })
    return
  }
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
  '未找到子代理简报：mortis-memory 派活走 briefPath 注入；手动补派才调 subagent，prompt 只贴 `DISPATCH aN <task_id>` 一行，bridge 按 task_id 读本地 briefs/<task_id>.md 注入。无 task_id 或 brief 文件不存在/为空不许派。'

// 聊天代理的 final 直接回群；不跟 AGENTS.md 的 lead 汇报口径抢，单独在 brief 尾部追加。
const CHAT_BRIEF_RULES =
  '\n\n[聊天代理硬性规则] 禁止调用 send_message，禁止向 lead 汇报或写 lead report；你的 final 就是群消息，直接输出，不要再转发或上报。'

const WAKE_PATH = '/tba-bridge/wake'
const DISPATCH_PATH = '/tba-bridge/dispatch'
const CLEAR_PATH = '/tba-bridge/clear'
// mortis-memory leadN 命令：按指定 cwd 新建/复用 DSH 根会话。
const CREATE_SESSION_PATH = '/tba-bridge/session/create'
// mortis memory 读本轮 lead 备注：GET /tba-bridge/note?sessionId=<sid>
const NOTE_PATH = '/tba-bridge/note'
// Web GUI 设置分区自有读写通道；不依赖 DSH settings 是否服务本 entry。
const SETTINGS_PATH = '/tba-bridge/settings'
// 点击「获取可用模型」时从 DSH 实时 llm 注册表读取 provider/model。
const MODELS_PATH = '/tba-bridge/models'
const CLEAR_SUMMARY_TEXT = '[tba-clear] 历史已按固定模板截断；本次未调用 LLM 摘要。'
const CLEAR_COMMAND_USAGE = 'Usage: /tba clear | /tba model wake|dispatch <provider> <model> [reasoningEffort]'
const MAX_BODY_BYTES = 64 * 1024
// 自动 compact：上下文压力 >=75% 且冷却 3 个已完成轮次后，在 root/lead turn/end 触发。
const AUTO_COMPACT_RATIO = 0.75
const AUTO_COMPACT_COOLDOWN_TURNS = 3
const autoCompactTurns = new Map()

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

// The advertised DSH Web GUI URL (same value as webApp.getAdvertisedUrl() /
// DSH_WEB_URL). Published to tba data/_bridge-status.json for startup discovery.
function resolveAdvertisedUrl(ctx) {
  for (const scope of [ctx.root, ctx]) {
    try {
      const webApp = scope?.webApp ?? scope?.get?.('webApp')
      const url = webApp?.getAdvertisedUrl?.()
      if (typeof url === 'string' && /^https?:\/\//i.test(url)) return url
    } catch {}
  }
  return ''
}

function wakeText(kind, payload) {
  const body = typeof payload.text === 'string' ? payload.text : ''
  const taskId = typeof payload.taskId === 'string' ? payload.taskId : ''
  const role = typeof payload.role === 'string' ? payload.role : ''
  // wake payload 只带 taskId + role；不再有 claimId/claim= 文案。
  const ref = [taskId ? `taskId=${taskId}` : '', role ? `role=${role}` : ''].filter(Boolean).join(' ')
  if (kind === 'mortis-task') {
    return body
  }
  if (kind === 'task-ready') {
    return `[tba 就绪] ${ref || 'taskId=?'} ${payload.dispatchPath || '?'}\n${body}`
  }
  if (kind === 'subagent-final') {
    return body || `[子代理完成] ${ref || 'taskId=?'}`
  }
  return `[tba 回复] ${ref}\n${body}`
}

function isSubagentSettlementNotice(message) {
  if (message?.source?.form !== 'notice') return false
  // DSH 子代理结算 notice（dsh-subagent createSettlementMessage）：正文首块固定
  // "Background subagent …"，source.kind=subagent-settled / form=notice。
  // 只静音 TBA 任务映射的结算本体；原生/非 tba 子代理的 notice 是 DSH 的正常
  // final 回传，必须留给 lead。send_message 的 relay（form=relay）也照常唤醒。
  return message.source.kind === 'subagent-settled'
}

let settlementNoticeGate = () => true
// 由 apply 在 finalRecorder 就绪后安装：只有 TBA 任务映射命中的子代理才静音。
export function registerSettlementNoticeGate(predicate) {
  settlementNoticeGate = typeof predicate === 'function' ? predicate : () => true
}

export function shouldSuppressSettlementNotice(message) {
  if (!isSubagentSettlementNotice(message)) return false
  try { return settlementNoticeGate(message) !== false } catch { return true }
}

// 快路径：把四个投递入口包在实例与原型上，TBA 子代理结算 notice 进不了 inbox。
// 只包 send 不够：followup/steer/inject 在原型上直接调 this.send，绕开实例上的 send。
const SUBAGENT_SETTLEMENT_FILTER_ENTRY = Symbol.for('dsh-tba-bridge.subagent-settlement-notice')
export function installSubagentSettlementFilter(agent, diag = () => {}) {
  if (!agent) return
  // clear/resume 会把同一会话换成新的 agent 实例；只包实例会漏掉新对象。
  // 实例 + 原型都包：原型保证之后新建/替换的 agent 也走同一拦截器。
  const proto = Object.getPrototypeOf(agent)
  const targets = proto && proto !== Object.prototype && !proto[SUBAGENT_SETTLEMENT_FILTER_ENTRY]
    ? [agent, proto]
    : [agent]
  const patched = []
  for (const target of targets) {
    if (!target || target[SUBAGENT_SETTLEMENT_FILTER_ENTRY]) continue
    const methods = {}
    for (const name of ['send', 'followup', 'steer', 'inject']) {
      const original = target[name]
      if (typeof original !== 'function') continue
      methods[name] = original
      target[name] = function (...args) {
        if (isSubagentSettlementNotice(args[0])) {
          if (shouldSuppressSettlementNotice(args[0])) {
            diag({ phase: 'subagent-settled-dropped-fast', agentId: this?.id, method: name, messageId: args[0]?.id, kind: args[0]?.source?.kind })
            return
          }
          diag({ phase: 'subagent-settled-native-kept', agentId: this?.id, method: name, messageId: args[0]?.id })
        }
        return original.apply(this, args)
      }
    }
    if (Object.keys(methods).length === 0) continue
    try {
      Object.defineProperty(target, SUBAGENT_SETTLEMENT_FILTER_ENTRY, { value: true, enumerable: false })
      patched.push(target === agent ? 'instance' : 'prototype')
    } catch {}
  }
  if (patched.length) diag({ phase: 'subagent-settled-filter-installed', agentId: agent.id, targets: patched })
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
export const inject = ['agents', 'subagents', 'commands', 'tools', 'workingDirectory']

// schemastery 由 DSH profile 提供；link 安装的 bundle 可能解析不到裸包名，
// 于是按 DSH_PROFILE_DIR 兜一层绝对路径。本地无 DSH 时用最小同形 stub 让单测可跑。
async function loadSchema() {
  try { return (await import('@deepseek-ai/schemastery')).default } catch {}
  // 必须与 DSH 自己的 dsh-settings 使用同一份 schemastery；profile 里那份版本不同，
  // schema 信封/volatile 引用可能与设置服务不互认。
  const install = String(process.env.DSH_INSTALL_DIR ?? '').trim()
  if (install) {
    try {
      const entry = join(install, '..', 'schemastery', 'lib', 'index.mjs')
      return (await import(pathToFileURL(entry).href)).default
    } catch {}
  }
  const profile = String(process.env.DSH_PROFILE_DIR ?? '').trim()
  if (profile) {
    try {
      const entry = join(profile, 'node_modules', '@deepseek-ai', 'schemastery', 'lib', 'index.mjs')
      return (await import(pathToFileURL(entry).href)).default
    } catch {}
  }
  // 测试用 stub 必须实现 Standard Schema 接口，否则 DSH cordis 调用
  // Config["~standard"].validate() 会抛 Cannot read properties of undefined (reading 'validate')。
  const node = (type) => {
    const schema = {
      type,
      meta: {},
      [Symbol.for('schemastery')]: true,
      get ['~standard']() {
        return { version: 1, vendor: 'stub', validate: (value) => ({ value }) }
      },
      default(value) { this.meta.default = value; return this },
      volatile() { this.meta.volatile = true; return this },
      description(text) { this.meta.description = text; return this },
    }
    return schema
  }
  return { any: () => node('any'), string: () => node('string'), array: (inner) => Object.assign(node('array'), { inner }),
    dict: (inner) => Object.assign(node('dict'), { inner }), object: (dict) => Object.assign(node('object'), { dict }) }
}

const z = await loadSchema()

// DSH 设置页里的两个独立模型选择：只作用于 bridge 自己的 wake/dispatch，
// 不再读取 DSH 当前会话/工作区历史模型，和 mortis-memory 的模型解耦。
// DSH 设置服务只识别 primitive volatile 字段；object 上的 volatile 不会进入
// volatileForm 的可写投影。旧的嵌套 wakeModel/dispatchModel 仅作读取兼容。
const legacyModelSchema = () => z.object({
  provider: z.string().default('').description('Provider id, e.g. deepseek'),
  model: z.string().default('').description('Model id'),
  reasoningEffort: z.string().default('').description('Optional reasoning effort'),
}).default({})

export const Config = z.object({
  leadRoots: z.array(z.string()).default(['D:\dev']),
  leadAgentPreset: z.string().default('tbaptc'),
  agentOptions: z.dict(z.any()).default({}),
  defaultAgentOptions: z.dict(z.any()).default({}),
  wakeModel: legacyModelSchema().description('Legacy nested wake model (read-only fallback)'),
  dispatchModel: legacyModelSchema().description('Legacy nested dispatch model (read-only fallback)'),
  localModel: legacyModelSchema().description('Custom model for tbaptc_local (read-only fallback)'),
  wakeProvider: z.string().default('').volatile().description('Provider for remote wake / lead sessions'),
  wakeModelId: z.string().default('').volatile().description('Model id for remote wake / lead sessions'),
  wakeEffort: z.string().default('').volatile().description('Reasoning effort for remote wake / lead sessions'),
  dispatchProvider: z.string().default('').volatile().description('Provider for dispatch / subagents'),
  dispatchModelId: z.string().default('').volatile().description('Model id for dispatch / subagents'),
  dispatchEffort: z.string().default('').volatile().description('Reasoning effort for dispatch / subagents'),
  localProvider: z.string().default('').volatile().description('Provider for tbaptc_local wake / dispatch'),
  localModelId: z.string().default('').volatile().description('Model id for tbaptc_local wake / dispatch'),
  localEffort: z.string().default('').volatile().description('Reasoning effort for tbaptc_local wake / dispatch'),
})

export function apply(ctx, config = {}) {
  const logger = ctx.logger ?? console
  const dir = tbaDataDir()
  const diagPath = join(dir, '_bridge-status.json')
  const diagLogPath = join(dir, '_bridge-debug.jsonl')
  let advertisedUrl = ''
  const diag = (extra) => {
    try {
      const row = { at: new Date().toISOString(), dir, ctxHasAgents: !!ctx.agents, ...(advertisedUrl ? { dshWebUrl: advertisedUrl } : {}), ...extra }
      writeFileSync(diagPath, JSON.stringify(row, null, 2))
      appendFileSync(diagLogPath, JSON.stringify(row) + '\n')
    } catch {}
  }
  diag({ phase: 'started', mode: 'http' })
  // 把 DSH 设置服务实际服务的命名空间写进诊断文件，便于确认 Config 是否被识别。
  void Promise.resolve().then(async () => {
    await ctx.root?.loader?.await?.()
    const settings = ctx.get?.('settings') ?? ctx.settings
    const namespaces = settings?.describe?.({ redactSecrets: true }).map((row) => String(row.ns))
    diag({ phase: 'settings-namespaces', namespaces: Array.isArray(namespaces) ? namespaces : [] })
  }).catch((error) => {
    diag({ phase: 'settings-namespaces-failed', error: String(error?.message ?? error) })
  })
  try {
    ctx.inject?.(['webApp'], (webCtx) => {
      const url = resolveAdvertisedUrl(webCtx)
      if (!url) return
      advertisedUrl = url
      diag({ phase: 'web-url' })
    })
  } catch {}
  // 子代理 settle notice：lead 只靠 send_message 那一轮收结论，结算本体静音。
  // 两道拦截，从早到晚：agent.send（根本进不了 inbox）→ inbox/inserted（已进就摘掉）。
  const guardSubagentSettlement = (agent) => {
    try {
      installSubagentSettlementFilter(agent, diag)
      return true
    } catch (error) {
      logger.warn?.(`dsh-tba-bridge: 安装子代理结算 notice 过滤失败 ${agent?.id ?? '?'}: ${error?.message ?? error}`)
      return false
    }
  }
  // 插件加载前就存在的 agent 也要装上：agent/created 不会再发一次，
  // 这正是旧实现漏掉「当前 agent」的那条路径。
  const agentRegistry = ctx.agents ?? ctx.get?.('agents')
  const agentsMarkChecked = new WeakSet()
  const checkAgentsMark = (session) => {
    if (!session || agentsMarkChecked.has(session)) return
    agentsMarkChecked.add(session)
    try { ensureAgentsMarkCurrent(session, config, diag) } catch {}
  }
  for (const agent of agentRegistry?.list?.() ?? []) {
    guardSubagentSettlement(agent)
    checkAgentsMark(agent?.session)
  }
  ctx.on('agent/created', ({ agent }) => {
    guardSubagentSettlement(agent)
    checkAgentsMark(agent?.session)
  }, { global: true })
  let noteRelayFromRecorder = () => {}
  ctx.on('agent/inbox/inserted', ({ agent, message }) => {
    noteRelayFromRecorder({ agent, message })
    if (!isSubagentSettlementNotice(message)) return
    if (!shouldSuppressSettlementNotice(message)) {
      diag({ phase: 'subagent-settled-native-kept-inbox', agentId: agent?.id, messageId: message?.id })
      return
    }
    try {
      agent?.inbox?.remove?.(message.id)
      logger.info?.(`dsh-tba-bridge: 摘掉子代理结算 notice ${agent?.id ?? '?'}/${message.id}`)
      diag({ phase: 'subagent-settled-notice-removed', agentId: agent?.id })
    } catch (error) {
      logger.warn?.(`dsh-tba-bridge: 摘掉子代理结算 notice 失败 ${agent?.id ?? '?'}: ${error?.message ?? error}`)
    }
  }, { global: true, prepend: true })

  const token = bridgeToken()
  const deliverOne = createDeliverOne(ctx, config, diag, logger)
  const printPoster = (sid, text) => startPrintPost(sid, text, { token, diag })


  // 子代理终答只落内部协调事件：保留 harness settlement notice 给 lead，
  // 不调用 deliverOne / replyFn / printPoster 的用户投递分支。
  const finalRecorder = createSubagentFinalRecorder({
    diag,
    usageLineFor: (sid) => readSessionUsageLine(sid),
    rootSessionFor: (session) => resolveRootSessionId(session, ctx.agents ?? ctx.get?.('agents')),
    wakeFn: async (payload) => {
      diag({ phase: 'subagent-final-internal', sessionId: payload?.sessionId, tag: payload?.tag,
        taskId: payload?.taskId, chars: payload?.answer?.length ?? 0 })
      return true
    },
  })
  noteRelayFromRecorder = (payload) => finalRecorder.noteRelay(payload)
  // TBA 映射子代理的 settlement notice 是 lead 内部协调事件，保留进 inbox。
  registerSettlementNoticeGate(() => false)

  // mortis wake 的任务外分支：同名 aN 复用 sendMessage，没有才 startActivation。
  // phasePrefix 只影响 diag。
  const activateBrief = async ({ sessionId, tag, taskId, title, brief, source = '', phasePrefix = 'dispatch', presetId = '' }) => {
    const agents = ctx.agents ?? ctx.get?.('agents')
    const subagents = ctx.subagents ?? ctx.get?.('subagents')
    if (!agents || !subagents || typeof subagents.startActivation !== 'function') {
      diag({ phase: phasePrefix + '-service-missing', sessionId, hasAgents: !!agents, hasSubagents: !!subagents,
        hasStart: typeof subagents?.startActivation, hasSend: typeof subagents?.sendMessage, hasList: typeof subagents?.listDescendants })
      return { status: 503, body: { ok: false, error: 'agents/subagents unavailable' } }
    }
    // 只认 payload 指定的会话，绝不拿同 cwd 的其它 root 兜底。
    const parent = agents.get?.(sessionId)
    if (!parent) {
      diag({ phase: phasePrefix + '-parent-missing', sessionId })
      return { status: 503, body: { ok: false, error: 'live lead agent not found' } }
    }
    const provider = ['spawn', 'fork', 'acp']
      .map((name) => subagents.getProvider?.(name))
      .find((p) => p && typeof p.name === 'string')
    if (!provider) {
      diag({ phase: phasePrefix + '-provider-missing', sessionId })
      return { status: 503, body: { ok: false, error: 'no subagent provider registered' } }
    }
    const ac = new AbortController()
    try {
      let existing = null
      if (typeof subagents.listDescendants === 'function' && typeof subagents.sendMessage === 'function') {
        const descendants = await subagents.listDescendants(parent.id, ac.signal)
        existing = (descendants ?? []).find((d) => d && d.kind !== 'diagnostic'
          && (d.name === tag || d.path === tag || d.label === tag)
          && (d.id ?? d.childId ?? d.sessionId))
      }
      if (existing) {
        const targetId = existing.id ?? existing.childId ?? existing.sessionId
        await subagents.sendMessage(
          parent,
          targetId,
          [{ type: 'text', text: brief }],
          { signal: ac.signal },
        )
        finalRecorder.remember([targetId, tag], taskId, tag, sessionId, source)
        diag({ phase: phasePrefix + '-reused', sessionId, taskId, tag, childId: targetId, source })
        return { status: 200, body: { ok: true, reused: true, name: tag, childId: targetId } }
      }
      // tbaptc_local 的派活走同一个「自选模型」；其它预设仍用 dispatchModel。
      // tba_dispatch 显式带调用会话 preset，避免根会话默认 tbaptc 误选派活模型。
      const resolvedPreset = presetId || agentPresetOfSession(parent.session) || String(config?.leadAgentPreset ?? '').trim()
      const modelKey = dispatchModelKey(resolvedPreset)
      const agentOptions = dispatchAgentOptions(config, resolvedPreset)
      diag({ phase: phasePrefix + '-model', source: agentOptions ? `config:${modelKey}` : 'none',
        provider: agentOptions?.provider ?? '', model: agentOptions?.model ?? '' })
      const started = await subagents.startActivation({
        provider: provider.name,
        label: title || tag,
        name: tag,
        prompt: [{ type: 'text', text: brief }],
        parent,
        signal: ac.signal,
        ...(agentOptions ? { agentOptions } : {}),
        // mortis-chat 的 final 已由 replyFn 写入 lead note/#print；caller delivery 不向 lead 投递结算通知。
        delivery: source === 'mortis-chat' ? 'caller' : 'parent',
      })
      finalRecorder.remember([started?.childId, started?.name, tag], taskId, tag, sessionId, source)
      diag({ phase: phasePrefix + '-activated', sessionId, taskId, tag, childId: started?.childId, name: started?.name, source })
      return { status: 200, body: { ok: true, reused: false, name: started?.name ?? tag, childId: started?.childId ?? '' } }
    } catch (e) {
      const message = String(e?.message ?? e)
      diag({ phase: phasePrefix + '-error', sessionId, taskId, tag, error: message })
      return { status: 503, body: { ok: false, error: message } }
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
    // a28/mortis sink：带 briefPath+localId 的 wake 是「任务外派活」，直接 activation；
    // 不再 deliverOne 注入 lead，避免同一条 mortis 任务初始 wake + 子代理完成 wake 双唤醒。
    const briefPath = typeof payload.briefPath === 'string' ? payload.briefPath.trim() : ''
    const localId = String(payload.localId ?? payload.taskId ?? '').trim()
    if (briefPath && localId) {
      const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId.trim() : ''
      const tag = typeof payload.tag === 'string' ? payload.tag.trim() : ''
      const source = typeof payload.source === 'string' ? payload.source.trim() : ''
      const isChat = source === 'mortis-chat'
      const tagOk = isChat ? /^[a-z][a-z0-9-]{0,31}$/.test(tag) : /^a\d{1,3}$/.test(tag)
      if (!sessionId || !tagOk) {
        sendJson(res, 400, { ok: false, error: isChat ? 'sessionId/chat name 必填' : 'sessionId/tag(aN) 必填' })
        return
      }
      // 聊天代理名就是 <平台>-<号>，不再塞 DISPATCH/aN 日志协议。
      const title = isChat ? tag : (source ? `${source}:${localId}` : localId)
      const brief = resolveWakeBrief(payload, isChat, tag, localId, title)
      if (readDispatchBrief(payload).error) {
        diag({ phase: 'wake-dispatch-brief-fallback', localId, briefPath })
      }
      const outcome = await activateBrief({
        sessionId, tag, taskId: localId, title, brief, source, phasePrefix: 'wake-dispatch',
      })
      sendJson(res, outcome.status, outcome.body)
      return
    }
    // ##N new：mortis-memory 旧链路把「请调用 tba_sub...」当成用户消息 wake 给新会话。
    // bridge 自己在内部完成 leadN 订阅绑定；agent 只收到 "you are lead"。
    const newLeadN = payload.kind === 'mortis-task' ? parseLeadSubInstruction(payload.text) : 0
    if (newLeadN) {
      const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId.trim() : ''
      void (async () => {
        try {
          const bound = await bindLeadForNewSession(ctx, config, { sessionId, leadN: newLeadN }, { diag })
          diag({ phase: bound ? 'wake-new-lead-bound' : 'wake-new-lead-bind-failed', leadN: newLeadN, sessionId })
        } catch (error) {
          diag({ phase: 'wake-new-lead-bind-error', leadN: newLeadN, sessionId, error: String(error?.message ?? error) })
        }
        const sessionIds = await resolveWakeSessionIds({ ...payload, leadN: newLeadN }, ctx, { diag })
        diag({ phase: 'wake-broadcast-targets', leadN: newLeadN, sessionIds })
        const ok = await deliverOne({ ...payload, text: 'u are lead, end turn with 喵', strictSession: true, sessionIds })
        if (!ok) logger.warn?.('dsh-tba-bridge: async wake delivery failed')
        diag({ phase: ok ? 'wake-async-delivered' : 'wake-async-failed', kind: payload.kind || 'reply', leadN: newLeadN })
      })().catch((error) => {
        logger.warn?.(`dsh-tba-bridge: async wake delivery error ${error?.message ?? error}`)
        diag({ phase: 'wake-async-error', error: String(error?.message ?? error) })
      })
      sendJson(res, 202, { ok: true, queued: true })
      return
    }
    // IM 侧（尤其 ##N 快捷指令）不能被 DSH 投递/Cold-resume 阻塞：
    // 先回 202 释放 Koishi/mortis-memory，投递转入后台并保留诊断。
    void (async () => {
      const sessionIds = await resolveWakeSessionIds(payload, ctx, { diag })
      diag({ phase: 'wake-broadcast-targets', sessionIds })
      return deliverOne({ ...payload, sessionIds })
    })().then((ok) => {
      if (!ok) logger.warn?.('dsh-tba-bridge: async wake delivery failed')
      diag({ phase: ok ? 'wake-async-delivered' : 'wake-async-failed', kind: payload.kind || 'reply' })
    }).catch((error) => {
      logger.warn?.(`dsh-tba-bridge: async wake delivery error ${error?.message ?? error}`)
      diag({ phase: 'wake-async-error', error: String(error?.message ?? error) })
    })
    sendJson(res, 202, { ok: true, queued: true })
  }

  // 兼容 tba CLI 的 dispatch 回执：仅本地激活，不访问 mortis。
  const dispatchHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'POST') { res.setHeader('allow', 'POST'); sendJson(res, 405, { ok: false, error: 'method not allowed' }); return }
    if (String(req.headers['content-type'] || '').split(';', 1)[0].trim().toLowerCase() !== 'application/json') {
      sendJson(res, 415, { ok: false, error: 'content-type must be application/json' }); return
    }
    if (!token || req.headers['x-tba-bridge-token'] !== token) { sendJson(res, 401, { ok: false, error: 'bad token' }); return }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { ok: false, error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { ok: false, error: 'invalid json' }); return }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      sendJson(res, 400, { ok: false, error: 'payload must be object' }); return
    }
    const sessionId = typeof payload.sessionId === 'string' ? payload.sessionId.trim() : ''
    const tag = typeof payload.tag === 'string' ? payload.tag.trim() : ''
    const taskId = typeof payload.taskId === 'string' ? payload.taskId.trim() : ''
    if (!sessionId || !/^a\d{1,3}$/.test(tag) || !taskId) {
      sendJson(res, 400, { ok: false, error: 'sessionId/tag/taskId 必填，tag 形如 a6' }); return
    }
    const title = typeof payload.title === 'string' ? payload.title.trim() : ''
    const local = readLocalBrief(taskId)
    const brief = local.brief || `DISPATCH ${tag} ${taskId}\n\n${title || taskId}`
    const outcome = await activateBrief({ sessionId, tag, taskId, title, brief, source: 'tba-dispatch', phasePrefix: 'dispatch' })
    sendJson(res, outcome.status, outcome.body)
  }

  if (ctx.tools?.register) {
    ctx.tools.register(defineTool({
      name: 'tba_dispatch',
      description: 'Create a DSH subagent directly from tag/title/brief; Teambition/mortis updates are best-effort.',
      parameters: {
        type: 'object',
        additionalProperties: false,
        required: ['tag', 'title', 'brief'],
        properties: {
          tag: { type: 'string', description: 'Subagent tag aN (a1, a2, ...).' },
          title: { type: 'string', description: 'Subagent label.' },
          brief: { type: 'string', description: 'Full self-contained brief.' },
        },
      },
      output: {
        schema: { type: 'object', additionalProperties: false, required: ['task_id', 'tag'], properties: {
          task_id: { type: 'string' }, tag: { type: 'string' },
        } },
        render: (_args, value) => [{ type: 'text', text: `tba_dispatch ${value.tag} ${value.task_id}` }],
      },
      async execute(args, exec) {
        const tag = String(args?.tag ?? '').trim()
        if (!/^a[1-9]\d*$/.test(tag)) throw new Error(`tba_dispatch: invalid tag ${tag}`)
        const title = String(args?.title ?? '').trim()
        const brief = String(args?.brief ?? '').trim()
        if (!title || !brief) throw new Error('tba_dispatch: title and brief must be non-empty')
        const session = exec?.agent?.session
        const callerPreset = agentPresetOfSession(session)
        const sessionId = resolveRootSessionId(session, ctx.agents ?? ctx.get?.('agents'))
          || String(session?.header?.id ?? session?.id ?? '').trim()
        if (!sessionId) throw new Error('tba_dispatch: cannot resolve caller lead session')
        const taskId = `local-${randomUUID().slice(0, 8)}`
        const cwd = await resolveToolCwd(ctx, exec)
        if (tbaProjectBinding(cwd)) {
          try {
            const child = spawn('tba', ['task', 'new', '--title', title, '--text', brief, '--tag', tag], {
              cwd, detached: true, stdio: 'ignore', windowsHide: true,
            })
            child.on('error', () => {})
            child.unref?.()
          } catch {}
        }
        try {
          const dir = join(tbaDataDir(), 'briefs')
          mkdirSync(dir, { recursive: true })
          writeFileSync(join(dir, `${taskId}.md`), brief)
        } catch {}
        finalRecorder.remember([tag], taskId, tag, sessionId, 'tba-dispatch')
        const outcome = await activateBrief({ sessionId, tag, taskId, title, brief, source: 'tba-dispatch', phasePrefix: 'tool-dispatch', presetId: callerPreset })
        diag({ phase: 'tool-dispatch', sessionId, taskId, tag, status: outcome.status })
        return { task_id: taskId, tag }
      },
    }))
  }

  // tba_sub：tba 模式下用工具调用替代在 DSH 里发 `tba sub [--lead N]`。
  // 连接检查失败直接返回绑定失败；未带 N 时复用本项目的 leadN 或建议顺序空缺号。
  if (ctx.tools?.register) {
    ctx.tools.register(defineTool({
      name: 'tba_sub',
      description: 'Bind the current tba-mode DSH session to leadN; reuses the leadN for this project when leadN is omitted.',
      parameters: {
        type: 'object',
        additionalProperties: false,
        properties: {
          leadN: { type: 'integer', minimum: 1, description: 'leadN from --lead <N>; omit to reuse this project leadN.' },
        },
      },
      output: {
        schema: { type: 'object', additionalProperties: false, required: ['ok', 'text'], properties: {
          ok: { type: 'boolean' }, text: { type: 'string' },
        } },
        render: (_args, value) => [{ type: 'text', text: String(value?.text ?? '') }],
      },
      async execute(args, exec) {
        const cwd = await resolveToolCwd(ctx, exec)
        const agents = ctx.agents ?? ctx.get?.('agents')
        const session = exec?.agent?.session
        const sessionId = resolveRootSessionId(session, agents)
          || String(session?.header?.id ?? session?.id ?? '').trim()
        const bridgeOk = !!agents && !!resolveWebServer(ctx)
        const mortisOk = await mortisAvailable()
        if (!bridgeOk || !mortisOk || !sessionId) {
          const text = `绑定失败：bridge=${bridgeOk ? '已连接' : '未连接'}，mortis-memory=${mortisOk ? '已连接' : '未连接'}，session=${sessionId || '缺失'}`
          diag({ phase: 'tba-sub-no-connection', bridgeOk, mortisOk, sessionId })
          return { ok: false, text }
        }
        let data
        try { data = await fetchMortisJson('/api/lead/bindings') } catch (e) {
          const text = `绑定失败：读取 mortis-memory leadN 列表失败（${String(e?.message ?? e)}）`
          diag({ phase: 'tba-sub-bindings-failed', error: text })
          return { ok: false, text }
        }
        const bindings = Array.isArray(data?.bindings) ? data.bindings : []
        const project = tbaProjectBinding(cwd) || basename(cwd)
        const wanted = Number(args?.leadN ?? args?.n ?? args?.N)
        if (Number.isInteger(wanted) && wanted > 0) {
          const outcome = await bindExplicitLead(ctx, config, { cwd, sessionId, leadN: wanted, project }, diag)
          if (outcome.ok) diag({ phase: 'tba-sub-bound', leadN: wanted, sessionId: outcome.sessionId, cwd })
          return { ok: outcome.ok, text: outcome.text }
        }
        const hit = leadBindingForCwd(bindings, cwd, project)
        if (!hit) {
          const next = Number(data?.nextLeadN) > 0 ? Number(data.nextLeadN) : 1
          const text = `lead没有此项目，请调用 tba_sub({${next}}) 工具完成 lead${next} 订阅绑定，不要运行 tba sub 命令。`
          diag({ phase: 'tba-sub-no-project', next, project, cwd, sessionId })
          return { ok: false, text }
        }
        try {
          await bindLeadInMortis(Number(hit.n), sessionId, hit.cwd || cwd, hit.project || project, hit.task_id || '')
          const text = `lead${hit.n}：已更新 session=${sessionId}`
          diag({ phase: 'tba-sub-session-updated', leadN: Number(hit.n), sessionId, cwd })
          return { ok: true, text }
        } catch (e) {
          return { ok: false, text: `绑定失败：${String(e?.message ?? e)}` }
        }
      },
    }))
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

  // leadN 会话创建：body {cwd, sessionId?}，仅 loopback + token。
  const createSessionHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'POST') { res.setHeader('allow', 'POST'); sendJson(res, 405, { error: 'method not allowed' }); return }
    if (!token || req.headers['x-tba-bridge-token'] !== token) { sendJson(res, 401, { ok: false, error: 'bad token' }); return }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { error: 'invalid json' }); return }
    let cwd
    try { cwd = resolveLeadCwd(payload?.cwd, leadRootsFromConfig(config)) } catch (e) {
      sendJson(res, 400, { ok: false, error: String(e?.message ?? e) }); return
    }
    try {
      const sid = await createLeadSession(ctx, config, {
        cwd,
        sessionId: payload?.sessionId,
        leadN: payload?.leadN,
        project: payload?.project,
        agentPreset: payload?.agentPreset,
      }, diag)
      sendJson(res, 200, { ok: true, sessionId: sid, cwd })
    } catch (e) {
      sendJson(res, 500, { ok: false, error: String(e?.message ?? e) })
    }
  }

  // memory Lua 用同一 token + loopback 读本轮 lead 备注（用户行 + lead 回复 + 用量行）。
  // sessionId 必填；由 mortis-memory 显式传入。
  const noteHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'GET') { res.setHeader('allow', 'GET'); sendJson(res, 405, { error: 'method not allowed' }); return }
    if (!token || req.headers['x-tba-bridge-token'] !== token) {
      sendJson(res, 401, { ok: false, error: 'bad token' }); return
    }
    let queried = ''
    let sinceRaw = null
    try {
      const url = new URL(req.url || '', 'http://127.0.0.1')
      queried = url.searchParams.get('sessionId') || ''
      sinceRaw = url.searchParams.get('since')
    } catch {}
    const sid = String(queried).trim()
    if (!sid) { sendJson(res, 400, { ok: false, error: 'sessionId required' }); return }
    const hasSince = sinceRaw !== null
    let since = 0
    if (hasSince) {
      since = Number(sinceRaw)
      if (!Number.isSafeInteger(since) || since < 0) {
        sendJson(res, 400, { ok: false, error: 'since must be a non-negative integer' })
        return
      }
    }
    const store = leadNoteOutboxStore()
    const latest = store.latest(sid)
    if (!hasSince && !latest) { sendJson(res, 404, { ok: false, error: 'note not found' }); return }
    const label = await leadLabelForSession(sid)
    const normalize = (note) => normalizeLeadUsageNote(note, label)
    const latestNote = latest ? normalize(latest.note) : ''
    if (!hasSince && !latestNote) { sendJson(res, 404, { ok: false, error: 'note not found' }); return }
    if (!hasSince) {
      sendJson(res, 200, {
        ok: true,
        sessionId: sid,
        note: latestNote,
        updatedAt: latest.updatedAt,
        seq: latest.seq,
      })
      return
    }
    const entries = store.since(sid, since).map((entry) => ({
      seq: entry.seq,
      updatedAt: entry.updatedAt,
      note: normalize(entry.note),
    }))
    sendJson(res, 200, {
      ok: true,
      sessionId: sid,
      entries,
      note: latestNote,
      updatedAt: latest?.updatedAt ?? 0,
      seq: latest?.seq ?? 0,
    })
  }

  // Web GUI 设置分区自有读写：DSH settings 不服务本 entry 时仍可编辑并持久化。
  const readSettingValues = () => settingValuesFromConfig(ctx.fiber?.effectiveConfig ?? config)
  const settingsHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method === 'GET') {
      sendJson(res, 200, { ok: true, values: readSettingValues() })
      return
    }
    if (req.method !== 'POST') {
      res.setHeader('allow', 'GET, POST')
      sendJson(res, 405, { error: 'method not allowed' })
      return
    }
    if (String(req.headers['content-type'] || '').split(';', 1)[0].trim().toLowerCase() !== 'application/json') {
      sendJson(res, 415, { ok: false, error: 'content-type must be application/json' })
      return
    }
    const raw = await readBoundedBody(req)
    if (raw === null) { sendJson(res, 413, { ok: false, error: 'payload too large' }); return }
    let payload
    try { payload = JSON.parse(raw) } catch { sendJson(res, 400, { ok: false, error: 'invalid json' }); return }
    const patch = {}
    for (const key of SETTING_KEYS) {
      if (payload?.[key] === undefined) continue
      if (typeof payload[key] !== 'string') { sendJson(res, 400, { ok: false, error: key + ' must be a string' }); return }
      patch[key] = payload[key]
    }
    for (const kind of ['wake', 'dispatch', 'local']) {
      const key = kind + 'Model'
      if (payload?.[key] === undefined) continue
      const selectionPatch = modelSelectionPatch(kind, payload[key])
      if (!selectionPatch) { sendJson(res, 400, { ok: false, error: key + ' needs provider and model' }); return }
      Object.assign(patch, selectionPatch)
    }
    if (!Object.keys(patch).length) { sendJson(res, 400, { ok: false, error: 'no setting fields' }); return }
    const editor = ctx.get?.('configEditor') ?? ctx.configEditor
    const entry = ctx.fiber?.entry
    if (!editor || !entry) { sendJson(res, 503, { ok: false, error: 'config editor unavailable' }); return }
    try {
      await editor.edit(entry, (current) => ({ ...current, ...patch }))
      diag({ phase: 'settings-http-saved', keys: Object.keys(patch) })
      sendJson(res, 200, { ok: true, values: { ...readSettingValues(), ...patch } })
    } catch (error) {
      const message = String(error?.message ?? error)
      diag({ phase: 'settings-http-failed', error: message })
      sendJson(res, 500, { ok: false, error: message })
    }
  }

  // 设置页「获取可用模型」：只读 DSH 的 llm 注册表，不读写会话/配置。
  const modelsHandler = async (req, res) => {
    if (!isLoopback(req)) { sendJson(res, 403, { ok: false, error: 'loopback only' }); return }
    if (req.method !== 'GET') {
      res.setHeader('allow', 'GET')
      sendJson(res, 405, { ok: false, error: 'method not allowed' })
      return
    }
    try {
      const catalog = await listAvailableModels(ctx, diag)
      sendJson(res, 200, { ok: true, ...catalog })
    } catch (error) {
      const message = String(error?.message ?? error)
      diag({ phase: 'models-http-failed', error: message })
      sendJson(res, 500, { ok: false, error: message })
    }
  }

  ctx.effect(() => {
    const webServer = resolveWebServer(ctx)
    const dispose = webServer?.register?.({ kind: 'exact', path: WAKE_PATH, handler: wakeHandler })
    const disposeDispatch = webServer?.register?.({ kind: 'exact', path: DISPATCH_PATH, handler: dispatchHandler })
    const disposeClear = webServer?.register?.({ kind: 'exact', path: CLEAR_PATH, handler: clearHandler })
    const disposeCreateSession = webServer?.register?.({ kind: 'exact', path: CREATE_SESSION_PATH, handler: createSessionHandler })
    const disposeNote = webServer?.register?.({ kind: 'exact', path: NOTE_PATH, handler: noteHandler })
    const disposeSettings = webServer?.register?.({ kind: 'exact', path: SETTINGS_PATH, handler: settingsHandler })
    const disposeModels = webServer?.register?.({ kind: 'exact', path: MODELS_PATH, handler: modelsHandler })
    if (!dispose || !disposeDispatch || !disposeClear || !disposeCreateSession || !disposeNote || !disposeSettings || !disposeModels) {
      logger.warn?.('dsh-tba-bridge: webServer 不可用，HTTP wake/dispatch/clear/session/create/note/settings/models 路由未注册')
    }
    return () => { dispose?.(); disposeDispatch?.(); disposeClear?.(); disposeCreateSession?.(); disposeNote?.(); disposeSettings?.(); disposeModels?.() }
  }, 'dsh-tba-bridge: HTTP wake/dispatch/clear/session/create/note/settings/models routes')

  // /tba clear：与 HTTP clear 走同一个 clearOne；命令名只取首段，子命令由 rawInput 判定。
  ctx.effect(() => {
    if (!ctx.commands?.register) {
      logger.warn?.('dsh-tba-bridge: commands 不可用，/tba 命令未注册')
      return
    }
    return ctx.commands.register({
      name: 'tba',
      description: 'tba clear: 清空上下文；tba model: 设置 wake/dispatch 模型并持久化',
      input: { hint: 'clear | model wake|dispatch <provider> <model> [reasoningEffort]' },
      handler: async (invocation) => {
        const raw = String(invocation.rawInput ?? '').trim()
        const setting = parseModelSettingCommand(raw)
        if (setting) {
          const editor = ctx.configEditor ?? ctx.get?.('configEditor')
          const entry = ctx.fiber?.entry
          if (!editor || !entry) return { kind: 'error', text: '配置编辑器不可用，无法通过 /tba model 写入' }
          try {
            await editor.edit(entry, current => ({ ...current, ...setting.values }))
            diag({ phase: 'model-setting-saved', kind: setting.kind, ...setting.summary })
            return { kind: 'success', text: `已保存 ${setting.kind}: ${setting.summary.provider}/${setting.summary.model}` }
          } catch (error) {
            const message = String(error?.message ?? error)
            diag({ phase: 'model-setting-failed', kind: setting.kind, error: message })
            return { kind: 'error', text: `保存失败：${message}` }
          }
        }
        if (raw !== 'clear') return { kind: 'error', text: CLEAR_COMMAND_USAGE }
        const agent = invocation.agent
        const sessionId = agent?.session?.id ?? agent?.id
        if (!sessionId) return { kind: 'error', text: '无法定位当前会话' }
        return clearOne(sessionId).then(clearCommandResult)
      },
    })
  }, 'dsh-tba-bridge: /tba command')

  ctx.on('tools/pre-execute', async (exec, next) => {
    // 每次工具调用再兜一次：clear/resume 换实例或被前面监听器漏掉的 agent 都能补上。
    if (exec?.agent) guardSubagentSettlement(exec.agent)
    if (exec.name !== 'subagent' && exec.name !== 'subagent_fork') return next()
    const args = exec.arguments && typeof exec.arguments === 'object' && !Array.isArray(exec.arguments) ? exec.arguments : {}
    const prompt = typeof args.prompt === 'string' ? args.prompt.trim() : ''
    const taskId = parseDispatchTaskId(prompt)
    // 原生 subagent 没有 DISPATCH 简报是正常用法，不记 brief-denied；只有
    // 看起来是 TBA dispatch 但 task id 缺失/简报不可读时才记 denial。
    if (!taskId) return next()
    const { brief, error } = readLocalBrief(taskId)
    if (error) { diag({ phase: 'brief-denied', tool: exec.name, taskId, error }); return next() }
    exec.injectedTbaBrief = brief
    diag({ phase: 'brief-read', tool: exec.name, taskId })
    const tag = prompt.match(/^DISPATCH\s+(a\d+)\s+/)?.[1] ?? ''
    const rootSid = resolveRootSessionId(exec.agent?.session, ctx.agents ?? ctx.get?.('agents'))
    finalRecorder.remember([tag], taskId, tag, rootSid)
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


  // root/lead 会话结束后的自动 compact：压力达标 + 冷却 3 轮，沿用 DSH /compact 命令
  // （命令自身会拒绝非空闲/正在压缩），不新增 HTTP 路由。
  const maybeAutoCompact = async (session) => {
    const sid = String(session?.id ?? '').trim()
    if (!sid) return
    const key = safeSessionFile(sid)
    const turns = Math.min(AUTO_COMPACT_COOLDOWN_TURNS, Number(autoCompactTurns.get(key) ?? 0) + 1)
    autoCompactTurns.set(key, turns)
    const snapshot = projectedPressureSnapshot(sid)
    if (!autoCompactDue(snapshot, turns)) return
    autoCompactTurns.set(key, 0)
    const agents = ctx.agents ?? ctx.get?.('agents')
    const commands = ctx.commands ?? ctx.get?.('commands')
    if (!commands?.execute) {
      diag({ phase: 'auto-compact-no-command', sid })
      return
    }
    const agent = agents?.get?.(sid)
      ?? (agents?.list?.() ?? []).find((a) => a && (a.id === sid || a.session?.id === sid))
    if (!agent) {
      diag({ phase: 'auto-compact-no-agent', sid })
      return
    }
    try {
      const ac = new AbortController()
      const result = await commands.execute(agent, '/compact', [], ac.signal)
      diag({ phase: result?.kind === 'error' ? 'auto-compact-busy' : 'auto-compact',
        sid, projected: snapshot.projected, ratio: Number(snapshot.ratio.toFixed(3)), turns,
        text: String(result?.text ?? '').slice(0, 120) })
    } catch (error) {
      diag({ phase: 'auto-compact-error', sid, error: String(error?.message ?? error) })
    }
  }

  // lead 主会话回复镜像：只看 root session 的最终 assistant 文本，turn 完成才落盘交给 tba。
  ctx.on('session/event', (session, event) => {
    if (!isRootSession(session)) return
    if (event?.type === 'user/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) leadUserText.set(safeSessionFile(session.id), text)
      // 当前工作区发会话即把匹配 leadN 的 sessionID 更新到新会话。
      const bindSid = String(session?.id ?? session?.header?.id ?? '').trim()
      const bindCwd = sessionCwd(session)
      if (bindSid && bindCwd) {
        void (async () => {
          try {
            if (await mortisAvailable()) {
              await autoBindLeadForSession(session, ctx, { diag })
              return
            }
            const child = spawn('tba', ['session', 'set', bindCwd, bindSid], {
              cwd: bindCwd, detached: true, stdio: 'ignore', windowsHide: true,
            })
            child.on('error', () => {})
            child.unref?.()
          } catch {}
        })()
      }
      return
    }
    if (event?.type === 'assistant/message') {
      const text = assistantTextOf(event.data?.message)
      if (text) leadAssistantText.set(safeSessionFile(session.id), text)
      return
    }
    if (event?.type === 'turn/end' && event.data?.reason?.kind === 'completed') {
      void (async () => {
        const sid = String(session?.id ?? '').trim()
        const key = safeSessionFile(sid)
        const content = composeLeadTurnContent(leadUserText.get(key), leadAssistantText.get(key))
        if (sid && content) {
          const label = await leadLabelForSession(sid)
          const line = readLeadUsageLine(sid, undefined, label) || lastUsageLine(latestLeadNoteText(sid))
          const text = composeLeadUsageNote(content, line)
          let printResult
          try { printResult = await printPoster(sid, text) } catch (error) {
            diag({ phase: 'print-post-error', sessionId: sid, error: String(error?.message ?? error) })
          }
          if (printResult?.handled) {
            if (printResult?.pending) void printResult.pending
            leadUserText.delete(key)
            leadAssistantText.delete(key)
            diag({ phase: 'lead-answer-print-post', sessionId: sid, chars: text.length })
            return
          }
        }
        await flushLeadUsage(session, diag)
      })()
      // lead 与 root 同一入口：turn/end 后按压力/冷却决定是否 /compact。
      void withClearMutex(() => maybeAutoCompact(session))
    }
  }, { global: true })

  // a19: 子代理最终答复自动回写任务；子代理自己不碰 tba ask --done --text / report。
  ctx.on('session/event', (session, event) => {
    void finalRecorder.onSessionEvent(session, event)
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
