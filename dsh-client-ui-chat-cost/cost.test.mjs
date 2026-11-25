import test from 'node:test'
import assert from 'node:assert/strict'
import { formatUsageCost, formatUsageLabel } from './cost.js'

const usage = {
  totalTokens: 426517,
  uncachedInputTokens: 1479,
  cacheReadTokens: 421952,
  cacheWriteTokens: 0,
  outputTokens: 3086,
}

test('Hy4 flash cost and credits', () => {
  assert.deepEqual(formatUsageCost(usage), { cost: '0.0154', credits: '0.22' })
})

test('label keeps two spaces and has no approx sign', () => {
  // The locale seat contributes the leading "用量 "; the fork contributes the rest.
  const label = `用量 ${formatUsageLabel('427K tok', usage)}`
  assert.equal(label, '用量 427K tok  ¥0.0154 / 0.22积分')
  assert.ok(!label.includes('≈'))
})

test('cache write tokens bill at the inference input rate', () => {
  // DSH input buckets are disjoint; Hy4 flash has no separate cache-write price ("-"),
  // so cache write joins uncached input at 0.5 元/1M.
  const withCacheWrite = { ...usage, cacheWriteTokens: 1_000_000 }
  const base = formatUsageCost(usage)
  const withWrite = formatUsageCost(withCacheWrite)
  assert.ok(Math.abs(Number(withWrite.cost) - Number(base.cost) - 0.5) < 1e-9)
  assert.equal((Number(withWrite.credits) - Number(base.credits)).toFixed(2), (0.5 / 0.07).toFixed(2))
  assert.deepEqual(withWrite, { cost: '0.5154', credits: '7.36' })
})
