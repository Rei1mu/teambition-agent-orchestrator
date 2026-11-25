/**
 * tba/tbaptc preset only. Chat preset does NOT mount this plugin.
 * Resident system rule (English, short):
 * Lead: user liaison, no execution; allocates sub-agents (reuse/new). Permits: merge, finalize, ask. All reports/ask/final rep: tba lead report <content>
 *
 * To delegate, see AGENTS.md / subagent brief; this rule is Lead-only.
 * Takes effect in NEW sessions after the bundle is installed/updated;
 * existing sessions need a reload. Only registers a systemPrompt section;
 * does not call tools or change profile settings.
 */
export const name = "tba-delegation-rule"
export const inject = ["systemPrompt"]

const RULE =
  "Lead: user liaison, no execution; allocates sub-agents (reuse/new). Permits: merge, finalize, ask. All reports/ask/final rep: tba lead report <content>"

export function apply(ctx) {
  ctx.effect(() => ctx.systemPrompt.section({
    name: "tba:delegation-rule",
    order: 10250,
    text: RULE,
  }), "tba-delegation-rule.section()")
}
