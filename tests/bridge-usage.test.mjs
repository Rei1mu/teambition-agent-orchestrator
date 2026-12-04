// bridge 把 DSH 投影缓存里的 token 用量格式化成 lead 备注最后一行。
// 备注写的是「按会话本轮增量」：同一会话两轮分别上报、不同会话互不串扰。
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { formatUsageCost, formatCompactTokens, formatLeadUsageLine, roundUsageForSession, readLeadUsageLine, readSessionUsageLine, composeLeadTurnContent, leadUsageArgs } from '../dsh-tba-bridge/index.js'

const usage = {
  uncachedInputTokens: 1479,
  cacheReadTokens: 421952,
  cacheWriteTokens: 0,
  outputTokens: 3086,
}

// 与聊天 UI 的用量金额/积分公式一致。
assert.deepEqual(formatUsageCost(usage), { cost: '0.0154', credits: '0.22' })
assert.equal(formatCompactTokens(426517), '427K')
assert.equal(formatCompactTokens(12_200), '12.2K')
assert.equal(formatCompactTokens(20_600_000), '20600K', '大数仍用 K，保持用量行格式一致')
assert.equal(formatLeadUsageLine(usage), 'leadN 427K ￥0.0154/0.22')
assert.equal(formatLeadUsageLine(usage, 'lead6'), 'lead6 427K ￥0.0154/0.22', '真实 lead 编号优先')
assert.equal(formatLeadUsageLine({}), '', '零用量不写行')

// 本轮内容整段覆盖：用户最后一条 + lead 回复，绝不拼旧备注。
assert.equal(composeLeadTurnContent('用户问题', 'lead 结论'), '用户：用户问题\n\nlead 结论')
assert.equal(composeLeadTurnContent('', 'lead 结论'), 'lead 结论')
assert.equal(composeLeadTurnContent('用户问题', ''), '用户问题')

// 会话内容只走 lead-usage 写 note：命令必须带完整 content + usage，且 bridge 不再调 lead-mirror。
const content = composeLeadTurnContent('用户问题', 'lead 结论')
const usageLine = formatLeadUsageLine(usage)
assert.deepEqual(leadUsageArgs('s-lead', content, usageLine), [
  'lead-usage', '--session-id', 's-lead',
  '--content', '用户：用户问题\n\nlead 结论',
  '--usage', 'leadN 427K ￥0.0154/0.22',
])
const source = readFileSync(new URL('../dsh-tba-bridge/index.js', import.meta.url), 'utf8')
assert.ok(!source.includes('flushLeadMirror'), 'bridge 不该再调 mirror')
assert.ok(!source.includes("'lead-mirror'"), 'bridge 不该再拉起 lead-mirror（待回复字段）')
assert.ok(source.includes('leadUsageArgs'), 'note 写入路径必须保留')

const root = mkdtempSync(join(tmpdir(), 'bridge-usage-'))
const sessions = join(root, 'sessions')
mkdirSync(sessions, { recursive: true })
const writeCache = (sid, totals) => writeFileSync(join(sessions, sid + '.json'), JSON.stringify({
  record: { rows: { tokenUsage: { val: { totals } } } },
}))
const plus = (a, b) => ({
  uncachedInputTokens: a.uncachedInputTokens + b.uncachedInputTokens,
  cacheReadTokens: a.cacheReadTokens + b.cacheReadTokens,
  cacheWriteTokens: a.cacheWriteTokens + b.cacheWriteTokens,
  outputTokens: a.outputTokens + b.outputTokens,
})

// 读缓存的首次上报：新会话从 0 起，本轮就是当前累计。
writeCache('s-test', usage)
assert.equal(readLeadUsageLine('s-test', sessions), 'leadN 427K ￥0.0154/0.22')
assert.equal(readLeadUsageLine('missing', sessions), '', '缓存缺失不抛错')

// 同一会话两轮：第二轮只报本轮增量（3K），不是会话累计（429K）。
const round2Delta = { uncachedInputTokens: 1000, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 2000 }
writeCache('s-test', plus(usage, round2Delta))
const round2Line = readLeadUsageLine('s-test', sessions)
assert.equal(round2Line, 'leadN 3K ￥0.0045/0.06', '第二轮只报本轮增量')
assert.notEqual(round2Line, formatLeadUsageLine(plus(usage, round2Delta)), '备注不能是累计总量')
assert.equal(readLeadUsageLine('s-test', sessions), '', '累计没涨的本轮不写用量行')

// 不同会话互不串扰：各自用自己的累计快照算增量。
const small = { uncachedInputTokens: 200, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 100 }
writeCache('s-other', small)
assert.equal(readLeadUsageLine('s-other', sessions), 'leadN 300 ￥0.0003/0.00', '另一新会话也是从 0 起')
writeCache('s-test', plus(plus(usage, round2Delta), { uncachedInputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 500 }))
assert.equal(readLeadUsageLine('s-test', sessions), 'leadN 500 ￥0.0010/0.01', 's-test 第二轮增量不受别的会话影响')
assert.equal(readLeadUsageLine('s-other', sessions), '', 's-other 累计没涨，自己的快照没被 s-test 改动')

// 备注里的用量行就是本轮增量：leadUsageArgs 原样带上，不混入总量。
assert.deepEqual(leadUsageArgs('s-other', content, round2Line), [
  'lead-usage', '--session-id', 's-other',
  '--content', '用户：用户问题\n\nlead 结论',
  '--usage', 'leadN 3K ￥0.0045/0.06',
])

// 子代理走同一份投影缓存/增量口径，只换会话 id，绝不复用 lead 快照。
writeCache('s-sub', small)
assert.equal(readSessionUsageLine('s-sub', sessions), 'leadN 300 ￥0.0003/0.00', '子会话首轮从 0 起')
assert.equal(readSessionUsageLine('s-sub', sessions), '', '子会话无新增不写行')

// 纯函数层再验一次：同会话两轮 / 不同会话 / 缓存回退按 0 兜底。
const a = roundUsageForSession('s-fn', usage)
assert.deepEqual(a, usage, '新会话首轮增量等于当前累计')
const b = roundUsageForSession('s-fn', plus(usage, round2Delta))
assert.deepEqual(b, round2Delta, '第二轮只返回差值')
assert.deepEqual(roundUsageForSession('s-fn2', round2Delta), round2Delta, '另一会话独立起账')
assert.equal(roundUsageForSession('s-fn', usage), null, '累计回退不写负数')

rmSync(root, { recursive: true, force: true })
console.log('BRIDGE_USAGE_OK')
