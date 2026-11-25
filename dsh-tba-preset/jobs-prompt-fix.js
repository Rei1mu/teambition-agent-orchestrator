/**
 * tba / tbaptc only. Rewrites the built-in tool:jobs guidance in the assembled
 * system prompt without registering a second section of the same name.
 *
 * The built-in @deepseek-ai/dsh-tool-jobs registers section "tool:jobs" in the
 * preset scope. A shadow plugin in that same scope would throw on a duplicate
 * name, so this plugin uses the system-prompt/assemble waterfall instead: the
 * listener is owned by the preset scope and therefore receives assemblies for
 * every agent composed under it, replacing only the collecting clause. All job
 * tools and the rest of the section text stay exactly as shipped.
 */
export const name = "jobs-prompt-fix"

const OLD_CLAUSE =
  "Before giving a final answer, collect every still-relevant job with job_output (set wait: true only when you are genuinely blocked on it), and job_kill jobs that stopped mattering."
const NEW_CLAUSE =
  "Before giving a final answer, collect valid job_output only for regular job_* tasks; exclude serve_* (set wait: true only when you are genuinely blocked on it), and job_kill jobs that stopped mattering."

function rewrite(assembly) {
  if (assembly === null || typeof assembly !== "object" || !Array.isArray(assembly.sections)) return assembly
  let changed = false
  const sections = assembly.sections.map((section) => {
    if (section === null || typeof section !== "object" || section.name !== "tool:jobs") return section
    if (typeof section.text !== "string" || !section.text.includes(OLD_CLAUSE)) return section
    changed = true
    return { ...section, text: section.text.replace(OLD_CLAUSE, NEW_CLAUSE) }
  })
  return changed ? { ...assembly, sections } : assembly
}

export function apply(ctx) {
  ctx.on("system-prompt/assemble", (assembly, _context, next) => {
    const result = next()
    return result && typeof result.then === "function"
      ? result.then((value) => rewrite(value))
      : rewrite(result)
  })
}
