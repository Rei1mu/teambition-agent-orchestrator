import test from 'node:test'
import assert from 'node:assert/strict'
import {
  buildSubServeCommand,
  parseSubServeCommand,
  parseSubServeCommandFromSession,
  subServeServerSupported,
} from './tba-serve-command.js'

test('parses tba sub <server> --lead N from raw prompt', () => {
  assert.deepEqual(parseSubServeCommand('tba sub mortis --lead 1'), { server: 'mortis', leadN: 1 })
  assert.deepEqual(parseSubServeCommand('tba sub --lead 3'), { server: null, leadN: 3 })
  assert.deepEqual(parseSubServeCommand('tba sub mortis --lead=12'), { server: 'mortis', leadN: 12 })
  assert.deepEqual(parseSubServeCommand('tba sub mortis --lead9'), { server: 'mortis', leadN: 9 })
  assert.deepEqual(parseSubServeCommand('#lead7 tba sub mortis'), { server: 'mortis', leadN: 7 })
})

test('ignores placeholder leadN and keeps the newest explicit command', () => {
  assert.equal(parseSubServeCommand('tba sub mortis --leadN'), null)
  const prompt = 'tba sub mortis --leadN\n用户: tba sub mortis --lead 2'
  assert.deepEqual(parseSubServeCommand(prompt), { server: 'mortis', leadN: 2 })
})

test('reads the command from DSH session user messages', () => {
  const session = {
    deriveMessages: () => [
      { role: 'system', content: [{ type: 'text', text: 'tba sub mortis --lead 99' }] },
      { role: 'user', content: [{ type: 'text', text: 'tba sub mortis --leadN' }] },
      { role: 'user', content: [{ type: 'text', text: 'tba sub mortis --lead 1' }] },
    ],
  }
  assert.deepEqual(parseSubServeCommandFromSession(session), { server: 'mortis', leadN: 1 })
  assert.equal(parseSubServeCommandFromSession({ deriveMessages: () => { throw new Error('cold') } }), null)
})

test('builds the CLI command only from supported servers', () => {
  assert.equal(buildSubServeCommand({ server: 'mortis', leadN: 1 }), 'tba sub mortis --lead 1')
  assert.equal(buildSubServeCommand({ server: 'mortis-memory', leadN: 4 }), 'tba sub mortis --lead 4')
  assert.equal(buildSubServeCommand({ server: null, leadN: 2 }), 'tba sub --lead 2')
  assert.equal(subServeServerSupported('mortis'), true)
  assert.equal(subServeServerSupported(null), true)
  assert.equal(subServeServerSupported('other'), false)
})
