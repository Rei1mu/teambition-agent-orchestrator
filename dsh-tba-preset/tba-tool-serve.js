/**
 * tba-tool-serve — model-facing control for the long-lived tba sub listener.
 *
 * 方案 B: the listener is deliberately NOT registered in ctx.jobs. It lives in
 * a process-wide shared registry (also read by host-level dsh-tba-bridge), so
 * @deepseek-ai/dsh-tool-jobs never
 * observes a settlement and never wakes the owning session. Listeners are
 * reused only for the same workspace AND session: a new DSH session must
 * spawn its own `tba sub` so startup binds `lead: <new session id>` instead
 * of inheriting the previous session's lead task.
 *
 * The shell call still resolves the session's sandboxPolicy: without it the
 * Windows restricted token cannot write data/sub/*.lock (os error 5).
 */
import { ToolContextUnavailableError, defineTool } from "@deepseek-ai/dsh-tools"

const name = "tba-tool-serve"
const inject = ["tools", "shell", "workingDirectory", "sandboxPolicy"]

const COMMAND = "tba sub"
const TERMINAL = new Set(["completed", "killed", "failed"])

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
    description: "Start (or reuse) the tba sub listener.",
    parameters: {},
    output: {
      schema: {
        type: "object",
        additionalProperties: false,
        properties: {
          kind: { type: "string", required: true, const: "serve" },
          jobId: { type: "string", required: true },
          cwd: { type: "string", required: true },
        },
      },
      render: (_args, value) => [{
        type: "text",
        text: "",
      }],
      presentationMeta: (_args, value) => ({ cwd: value.cwd }),
    },
    async execute(_args, exec) {
      const owner = exec.agent?.id
      if (owner === undefined) throw new ToolContextUnavailableError("serve_start requires an owning agent")
      const cwd = await ctx.workingDirectory.ensure(exec.agent, exec.signal)
      const session = exec.agent?.session
      const rawSid = session?.header?.id ?? session?.id
      const sessionId = typeof rawSid === "string" && rawSid.length > 0 ? rawSid : undefined
      // One live listener per workspace AND session. A new session must start
      // a fresh `tba sub` (its startup binds `lead: <session id>`); reusing the
      // old process leaves the new session without a lead task.
      for (const [id, rec] of listeners) {
        if (!isLive(rec) || rec.cwd !== cwd) continue
        if (rec.sessionId === sessionId) {
          return { kind: "serve", jobId: id, cwd: rec.cwd }
        }
        // Same workspace, different session: stop the old listener first.
        rec.controller.abort("session changed")
        rec.proc?.kill()
        settle(rec, { status: "killed", detail: "session changed" })
      }
      const policy = sandboxPolicy?.resolve(exec.agent === undefined ? {} : { session: exec.agent.session })
      // DSH scrubs ambient DSH_* facts from child processes. The listener needs
      // the owning session id to title its lead task `lead: <session id>`;
      // without it tba falls back to `lead: unknown`. Both channels are explicit:
      // env survives the parent scrub, dshEnv is the managed DSH_* snapshot.
      const env = { TBA_DSH_HOST_PID: String(process.pid) }
      if (sessionId !== undefined) {
        env.DSH_SESSION_ID = sessionId
      }
      const spec = ctx.shell.resolve({
        command: COMMAND,
        workdir: cwd,
        onExpiry: "none",
        // The listener checks this PID and exits itself when this DSH host quits.
        // Only the listener started by this host gets the marker, so quitting one
        // workspace/instance never stops listeners owned by another host.
        env,
        ...env.DSH_SESSION_ID !== undefined
          ? { dshEnv: { DSH_SESSION_ID: env.DSH_SESSION_ID } }
          : {},
        ...policy !== undefined ? { sandboxPolicy: policy } : {},
      })
      const controller = new AbortController()
      const rec = {
        id: nextId(),
        owner,
        cwd: spec.workdir,
        sessionId,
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
      return { kind: "serve", jobId: rec.id, cwd: spec.workdir }
    },
    presentCall: () => presentJobCall("Start tba sub listener", "execute"),
  }))
}

export { apply, inject, name }
