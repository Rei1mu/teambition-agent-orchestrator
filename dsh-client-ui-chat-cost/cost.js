export function formatUsageCost(usage) {
  const uncached = usage.uncachedInputTokens || 0
  const cacheRead = usage.cacheReadTokens || 0
  const cacheWrite = usage.cacheWriteTokens || 0
  const output = usage.outputTokens || 0
  const cost = (uncached + cacheWrite) / 1e6 * 0.5 + cacheRead / 1e6 * 0.02 + output / 1e6 * 2
  return { cost: cost.toFixed(4), credits: (cost / 0.07).toFixed(2) }
}

export function formatUsageLabel(total, usage) {
  const { cost, credits } = formatUsageCost(usage)
  return `${total}  ¥${cost} / ${credits}积分`
}
