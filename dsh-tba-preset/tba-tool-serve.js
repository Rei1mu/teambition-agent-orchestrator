/**
 * tba-tool-serve — model-facing control for the long-lived tba sub listener.
 *
 * 方案 B: the listener is deliberately NOT registered in ctx.jobs. It lives in
 * a process-wide shared registry (also read by host-level dsh-tba-bridge), so
 * @deepseek-ai/dsh-tool-jobs never
 * observes a settlement and never wakes the owning session. Listeners are
 * reused only for the same workspace AND root session: a new root DSH session
 * must spawn its own `tba sub`, while subagents must reuse the root listener so
 * they cannot rebind /tba-bridge/session to a child id.
 *
 * The shell call still resolves the session's sandboxPolicy: without it the
 * Windows restricted token cannot write data/sub/*.lock (os error 5).
 */
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { homedir } from "node:os"
import { ToolContextUnavailableError, defineTool } from "@deepseek-ai/dsh-tools"
import { buildSubServeCommand, parseSubServeCommandFromSession, subServeServerSupported } from "./tba-serve-command.js"

const name = "tba-tool-serve"
const inject = ["tools", "shell", "workingDirectory", "sandboxPolicy"]

const COMMAND = "tba sub"
const TERMINAL = new Set(["completed", "killed", "failed"])

// The bridge publishes the live Web origin here; webApp.getAdvertisedUrl() is
// authoritative when reachable from the preset scope. Never hard-code a port.
let advertisedWebUrl = ""

function tbaDataDir() {
  if (process.env.TBA_DATA_DIR) return resolve(process.env.TBA_DATA_DIR)
  return join(homedir(), "tba", "data")
}

function resolveAdvertisedUrl(scope) {
  for (const candidate of [scope?.root, scope]) {
    try {
      const webApp = candidate?.webApp ?? candidate?.get?.("webApp")
      const url = webApp?.getAdvertisedUrl?.()
      if (typeof url === "string" && /^https?:\/\//i.test(url)) return url
    } catch {}
  }
  return ""
}

function bridgeStatusWebUrl() {
  try {
    const url = JSON.parse(readFileSync(join(tbaDataDir(), "_bridge-status.json"), "utf8"))?.dshWebUrl
    return typeof url === "string" && /^https?:\/\//i.test(url) ? url : ""
  } catch {}
  return ""
}

function listenerWebUrl() {
  return advertisedWebUrl || process.env.DSH_WEB_URL || bridgeStatusWebUrl()
}

function isSubagentSession(session) {
  const h = session?.header ?? {}
  return h.origin === "subagent" || (h.delegationDepth ?? 0) > 0
}

function isRootSession(session) {
  return !isSubagentSession(session)
}

function hostAgents(scope) {
  try {
    return scope?.root?.agents ?? scope?.root?.get?.("agents") ?? scope?.agents ?? scope?.get?.("agents")
  } catch {}
  return undefined
}

// A subagent must never publish its own session as the listener's lead id. Walk
// parentSession through the live agent registry, then fall back to a root in
// the same workspace.
function resolveRootSessionId(session, agents, cwd) {
  if (!session) return undefined
  if (isRootSession(session)) return session.header?.id ?? session.id
  const seen = new Set()
  let cursor = session
  for (let i = 0; i < 8; i += 1) {
    const parentId = cursor?.header?.parentSession ?? cursor?.parentSession
    if (typeof parentId !== "string" || parentId.length === 0 || seen.has(parentId)) break
    seen.add(parentId)
    const parentSession = agents?.get?.(parentId)?.session
    if (!parentSession) break
    if (isRootSession(parentSession)) return parentSession.header?.id ?? parentSession.id ?? parentId
    cursor = parentSession
  }
  const roots = (agents?.list?.() ?? []).filter((agent) => agent && isRootSession(agent.session))
  const sameCwd = roots.find((agent) => {
    const agentCwd = agent.session?.header?.cwd ?? agent.session?.cwd
    return agentCwd === cwd
  })
  const picked = sameCwd ?? roots[0]
  return picked?.session?.header?.id ?? picked?.session?.id ?? picked?.id
}

// The Web header reads this registry through the host-level dsh-tba-bridge
// routes. No ctx.jobs registration, so tool-jobs still never sees a settlement
// here.
const SERVE_REGISTRY_KEY = Symbol.for("dsh-tba-bridge.serve-listeners.v1")
function serveRegistry() {
  const root = globalThis
  if (root[SERVE_REGISTRY_KEY] === undefined) root[SERVE_REGISTRY_KEY] = new Map()
  return root[SERVE_REGISTRY_KEY]
}

// Host-wide, so the bridge bundle and every preset agent instance see the same
// listeners. DSH process restart clears the map.
const listeners = serveRegistry()
let sequence = 0

function nextId() {
  sequence += 1
  return `serve-${Date.now().toString(36)}-${sequence.toString(36)}`
}

function isLive(rec) {
  return !TERMINAL.has(rec.status)
}

function processOutcome(proc) {
  return proc.status === "killed"
    ? { status: "killed", detail: proc.signal !== null ? `signal: ${proc.signal}` : "killed before exit" }
    : { status: "completed", detail: `exit code: ${proc.exitCode ?? 0}` }
}

function settle(rec, outcome) {
  if (TERMINAL.has(rec.status)) return
  rec.status = outcome.status
  rec.detail = outcome.detail
  rec.finishedAt = Date.now()
}

function presentJobCall(title, kind) {
  return { card: "generic", title, kind }
}

function apply(ctx) {
  const sandboxPolicy = ctx.get("sandboxPolicy")
  const initialWebUrl = resolveAdvertisedUrl(ctx)
  if (initialWebUrl) advertisedWebUrl = initialWebUrl
  try {
    ctx.inject?.(["webApp"], (webCtx) => {
      const url = resolveAdvertisedUrl(webCtx)
      if (url) advertisedWebUrl = url
    })
  } catch {}

  // Own resources are released when this plugin's context is disposed. There is
  // no ctx.jobs owner cleanup to lean on any more. The HTTP views are registered
  // by host-level dsh-tba-bridge against this same registry; they never add a
  // ctx.jobs row or tool-jobs completion notice.
  // Preset scope may not resolve host webServer (ctx.get returns undefined in
  // strict mode), so route registration belongs to the bridge bundle.
  ctx.effect?.(() => {
    return () => {
      for (const rec of listeners.values()) {
        rec.controller.abort("plugin disposed")
        rec.proc?.kill()
        settle(rec, { status: "killed", detail: "plugin disposed" })
      }
      listeners.clear()
    }
  }, "tba-tool-serve listeners")

  ctx.tools.register(defineTool({
    name: "serve_start",
    description: "Start (or reuse) the tba sub listener; parses `tba sub <server> --leadN` from the current session when present.",
    parameters: {},
    output: {
      schema: {
        type: "object",
        additionalProperties: false,
        properties: {
          kind: { type: "string", required: true, const: "serve" },
          jobId: { type: "string", required: true },
          cwd: { type: "string", required: true },
          server: { type: "string" },
          leadN: { type: "integer" },
          sessionId: { type: "string" },
        },
      },
      render: (_args, value) => [{
        type: "text",
        text: "",
      }],
      presentationMeta: (_args, value) => ({
        cwd: value.cwd,
        ...value.server !== undefined ? { server: value.server } : {},
        ...value.leadN !== undefined ? { leadN: value.leadN } : {},
        ...value.sessionId !== undefined ? { sessionId: value.sessionId } : {},
      }),
    },
    async execute(_args, exec) {
      const owner = exec.agent?.id
      if (owner === undefined) throw new ToolContextUnavailableError("serve_start requires an owning agent")
      const cwd = await ctx.workingDirectory.ensure(exec.agent, exec.signal)
      const session = exec.agent?.session
      const rawSid = session?.header?.id ?? session?.id
      const sessionId = typeof rawSid === "string" && rawSid.length > 0 ? rawSid : undefined
      const fromSubagent = isSubagentSession(session)
      // Subagents inherit the AGENTS.md `serve_start` rule. They must never
      // replace the root listener: /tba-bridge/session and the lead task title
      // both have to stay bound to the root session id.
      const rootSessionId = fromSubagent
        ? resolveRootSessionId(session, hostAgents(ctx), cwd)
        : sessionId
      // root sid is mandatory before any reuse check: a child-bound/legacy
      // listener must never be reused or rebound to a subagent session id.
      if (fromSubagent && rootSessionId === undefined) {
        throw new ToolContextUnavailableError("serve_start from subagent requires a root session")
      }
      // serve_start is parameterless: recover `tba sub <server> --leadN` from the
      // current session instead of asking the model to repeat command arguments.
      const parsed = parseSubServeCommandFromSession(session)
      const server = parsed?.server ?? null
      const leadN = parsed?.leadN ?? null
      if (!subServeServerSupported(server)) {
        throw new ToolContextUnavailableError("serve_start: unsupported tba sub server \"" + server + "\"")
      }
      const command = buildSubServeCommand({ server, leadN }) || COMMAND
      const listenerOutput = (jobId, listenerCwd) => ({
        kind: "serve",
        jobId,
        cwd: listenerCwd,
        ...server !== null ? { server } : {},
        ...leadN !== null ? { leadN } : {},
        ...rootSessionId !== undefined ? { sessionId: rootSessionId } : {},
      })
      for (const [id, rec] of listeners) {
        if (!isLive(rec) || rec.cwd !== cwd) continue
        const sameSession = fromSubagent
          ? rec.sessionId === rootSessionId || rec.rootSessionId === rootSessionId
          : rec.sessionId === sessionId
        const sameCommand = (rec.server ?? null) === server && (rec.leadN ?? null) === leadN
        if (sameSession && sameCommand) return listenerOutput(id, rec.cwd)
        // Session or tba sub command changed: retire the old listener before spawning.
        rec.controller.abort("session or command changed")
        rec.proc?.kill()
        settle(rec, { status: "killed", detail: "session or command changed" })
      }
      const policy = sandboxPolicy?.resolve(exec.agent === undefined ? {} : { session: exec.agent.session })
      // DSH scrubs ambient DSH_* facts from child processes. The listener needs
      // the owning session id to title its lead task `lead: <session id>`;
      // without it tba falls back to `lead: unknown`. Both channels are explicit:
      // env survives the parent scrub, dshEnv is the managed DSH_* snapshot.
      const env = { TBA_DSH_HOST_PID: String(process.pid) }
      if (rootSessionId !== undefined) {
        env.DSH_SESSION_ID = rootSessionId
      }
      // tba sub uses DSH_WEB_URL for POST /tba-bridge/wake and /session. Use the
      // advertised Web origin from this DSH process, never a hard-coded port.
      const webUrl = listenerWebUrl()
      if (webUrl) env.DSH_WEB_URL = webUrl
      const dshEnv = {}
      if (env.DSH_SESSION_ID !== undefined) dshEnv.DSH_SESSION_ID = env.DSH_SESSION_ID
      if (env.DSH_WEB_URL !== undefined) dshEnv.DSH_WEB_URL = env.DSH_WEB_URL
      const spec = ctx.shell.resolve({
        command,
        workdir: cwd,
        onExpiry: "none",
        // The listener checks this PID and exits itself when this DSH host quits.
        // Only the listener started by this host gets the marker, so quitting one
        // workspace/instance never stops listeners owned by another host.
        env,
        ...(Object.keys(dshEnv).length > 0 ? { dshEnv } : {}),
        ...policy !== undefined ? { sandboxPolicy: policy } : {},
      })
      const controller = new AbortController()
      const rec = {
        id: nextId(),
        owner,
        cwd: spec.workdir,
        sessionId: rootSessionId,
        rootSessionId,
        fromSubagent,
        server,
        leadN,
        status: "running",
        detail: undefined,
        startedAt: Date.now(),
        finishedAt: undefined,
        controller,
        proc: undefined,
      }
      listeners.set(rec.id, rec)
      try {
        rec.proc = await ctx.shell.execute({ ...spec, signal: controller.signal })
        if (controller.signal.aborted) rec.proc.kill()
        void rec.proc.done.then(() => settle(rec, processOutcome(rec.proc)))
      } catch (error) {
        settle(rec, {
          status: controller.signal.aborted ? "killed" : "failed",
          detail: error instanceof Error ? error.message : String(error),
        })
      }
      return listenerOutput(rec.id, spec.workdir)
    },
    presentCall: () => presentJobCall("Start tba sub listener", "execute"),
  }))
}

export { apply, inject, name }
