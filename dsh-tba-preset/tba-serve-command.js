// serve_start 从当前 DSH 会话上下文解析 tba sub <server> --leadN。
// 纯函数，不依赖 DSH 模块，方便在 bundle 内和单测里共用。

const SERVER_ALIASES = new Map([
  ['mortis', 'mortis'],
  ['mortis-memory', 'mortis'],
  ['mortis_memory', 'mortis'],
  ['ws', 'mortis'],
])

// tba sub [server] --lead 1 / --lead=1 / --lead1 / --lead-1
const LEAD_FLAG_RE = /\btba\s+sub\b(?:\s+(?!--)([A-Za-z0-9][A-Za-z0-9._-]*))?[^\n]*?--lead(?:\s*=\s*|\s+|-|_)?(\d{1,6})\b/gi

// mortis 的 #leadN tba sub [server] 写法：会话正文也会带过来，兼容解析。
const LEAD_PREFIX_RE = /\b#?lead\s*(\d+)\s+tba\s+sub\b(?:\s+(?!--)([A-Za-z0-9][A-Za-z0-9._-]*))?/gi

export function normalizeServeServer(server) {
  if (server === undefined || server === null) return null
  const key = String(server).trim().toLowerCase()
  if (!key) return null
  return SERVER_ALIASES.get(key) ?? key
}

/** serve_start 只支持 mortis WS server；未知 server 会让 CLI 把参数当 task_id。 */
export function subServeServerSupported(server) {
  const key = normalizeServeServer(server)
  return key === null || key === 'mortis'
}

export function parseSubServeCommand(input) {
  const text = typeof input === 'string'
    ? input
    : Array.isArray(input)
      ? input.map((message) => messageText(message)).filter(Boolean).join('\n')
      : messageText(input)
  if (!text) return null

  let best = null
  for (const match of text.matchAll(LEAD_FLAG_RE)) {
    const candidate = { index: match.index, server: match[1], leadN: Number(match[2]) }
    if (!best || candidate.index > best.index) best = candidate
  }
  for (const match of text.matchAll(LEAD_PREFIX_RE)) {
    const candidate = { index: match.index, server: match[2], leadN: Number(match[1]) }
    if (!best || candidate.index > best.index) best = candidate
  }
  if (!best || !Number.isInteger(best.leadN) || best.leadN < 1) return null
  return { server: normalizeServeServer(best.server), leadN: best.leadN }
}

/** 从 DSH Session 的 model-visible user 消息里取最新一条 tba sub 命令。 */
export function parseSubServeCommandFromSession(session) {
  let messages
  try {
    messages = session?.deriveMessages?.()
  } catch {
    return null
  }
  if (!Array.isArray(messages)) return null
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    if (messages[i]?.role !== 'user') continue
    const parsed = parseSubServeCommand(messages[i])
    if (parsed) return parsed
  }
  return null
}

/** 生成真正交给 shell 的 tba sub 命令；没有 leadN 时退回裸 tba sub。 */
export function buildSubServeCommand(parsed) {
  const server = normalizeServeServer(parsed?.server)
  const leadN = Number(parsed?.leadN)
  const parts = ['tba', 'sub']
  if (server) parts.push(server)
  if (Number.isInteger(leadN) && leadN > 0) parts.push('--lead', String(leadN))
  return parts.join(' ')
}

function messageText(message) {
  const content = message?.content
  if (typeof content === 'string') return content
  if (!Array.isArray(content)) return ''
  return content
    .filter((block) => block && (block.type === 'text' || typeof block.text === 'string'))
    .map((block) => String(block.text ?? ''))
    .join('\n')
}
