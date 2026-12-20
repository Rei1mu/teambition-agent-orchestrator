// Appends the dsh-client-ui-chat-cost usage line to list_agents output.
const NAME = 'list-agents-usage'

export const inject = ['tools', 'sessionProjections']

// Same unit prices as dsh-client-ui-chat-cost/cost.js and dsh-tba-bridge/index.js:
// uncached input + cache write 0.5, cache read 0.02, output 2 CNY per 1M tokens;
// 1 credit = 0.07 CNY.
export function formatUsageCost(usage) {
  const uncached = usage?.uncachedInputTokens || 0
  const cacheRead = usage?.cacheReadTokens || 0
  const cacheWrite = usage?.cacheWriteTokens || 0
  const output = usage?.outputTokens || 0
  const cost = (uncached + cacheWrite) / 1e6 * 0.5 + cacheRead / 1e6 * 0.02 + output / 1e6 * 2
  return { cost: cost.toFixed(4), credits: (cost / 0.07).toFixed(2) }
}

function formatCompactTokens(total) {
  if (total < 1000) return String(total)
  const scaled = candidate => candidate >= 100
    ? String(Math.round(candidate))
    : String(Math.round(candidate * 10) / 10)
  return scaled(total / 1000) + 'K'
}

function usageLine(usage) {
  if (!usage) return ''
  const total = (usage.uncachedInputTokens || 0) + (usage.cacheReadTokens || 0)
    + (usage.cacheWriteTokens || 0) + (usage.outputTokens || 0)
  if (!total) return ''
  const { cost, credits } = formatUsageCost(usage)
  return `用量 ${formatCompactTokens(total)} tok ￥${cost}/${credits}积分`
}

function readTotals(ctx, session) {
  if (!ctx.sessionProjections?.snapshot || !session) return null
  const totals = ctx.sessionProjections.snapshot(session, ['tokenUsage'])?.values?.tokenUsage
  return totals && typeof totals === 'object' ? totals : null
}

export function apply(ctx) {
  ctx.on('tools/post-execute', async (exec, result, next) => {
    const downstream = await next()
    if (exec?.name !== 'list_agents' || result?.isError || downstream?.kind !== 'accept' || 'value' in downstream) {
      return downstream
    }
    try {
      const line = usageLine(readTotals(ctx, exec.agent?.session))
      if (!line) return downstream
      const content = [...(downstream.content ?? result.content ?? []), { type: 'text', text: `\n${line}` }]
      return { ...downstream, content }
    } catch (error) {
      ctx.logger?.warn?.(`${NAME}: usage projection read failed: ${error?.message ?? error}`)
      return downstream
    }
  })
}
