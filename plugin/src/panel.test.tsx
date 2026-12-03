// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// `orca plugin test plugin` runs this in Node with Orca's own runtime and checks.
import { assert, hostError, mockHost, mount, test } from 'orca/testing'
import { crowpcDev, logLines } from './fixtures'
import * as panel from './panel'

const SEED = 'https://crowpc-dev.tailnet.ts.net'

function view(machines: SpyhopFleetEntry[], error: string | null = null): SpyhopFleetView {
  return { seedUrl: SEED, fetchedAt: Date.now(), error, machines }
}

test('asks for the agent URL when none is set', async () => {
  const host = mockHost({
    requests: { 'fleet.get': { seedUrl: null, fetchedAt: null, error: null, machines: [] } }
  })
  const v = await mount(panel, { host })
  assert.ok(v.find({ label: 'No agent URL' }), v.summary().join('\n'))
  assert.deepEqual(v.errors, [])
  assert.deepEqual(v.warnings, [])
  assert.deepEqual(v.refusals, [])
  await v.unmount()
})

test('shows one machine, its failed unit, and a unit log on selection', async () => {
  const asked: unknown[] = []
  const host = mockHost({
    requests: {
      'fleet.get': view([crowpcDev]),
      'unit.logs': (input) => {
        asked.push(input)
        return { unit: input.unit, lines: logLines }
      }
    }
  })
  const v = await mount(panel, { host })
  assert.ok(v.find({ text: '1 failed' }), v.summary().join('\n'))
  const table = { role: 'grid' as const }
  assert.deepEqual(v.rowsOf(table), [
    'mercado-chileautos.timer',
    'mercado-merge.service',
    'orca-serve.service',
    'user:ci-node.timer'
  ])
  assert.match(v.find(table)?.text ?? '', /mercado-merge\.service FAILED: exit-code/)

  await v.selectRows(table, ['mercado-merge.service'])
  assert.deepEqual(asked, [{ machine: 'crowpc-dev', unit: 'mercado-merge.service', lines: 200 }])
  const code = v.find({ type: 'CodeView' })
  assert.ok(code, v.summary().join('\n'))
  assert.match(String(code.props.code), /python3\[4242\]: merge failed: no input/)
  assert.deepEqual(v.errors, [])
  assert.deepEqual(v.warnings, [])
  assert.deepEqual(v.refusals, [])
  await v.unmount()
})

test('shows an unreachable machine and a failed poll, and follows fleet.changed', async () => {
  const host = mockHost({
    requests: {
      'fleet.get': view([{ name: 'crowpc', url: 'https://crowpc.tailnet.ts.net', reachable: false, error: 'timeout' }], 'HTTP 403')
    }
  })
  const v = await mount(panel, { host })
  const summary = () => v.summary().join('\n')
  assert.match(summary(), /Cannot reach the agent/)
  assert.match(summary(), /crowpc is unreachable/)
  await v.post('fleet.changed', view([crowpcDev]))
  assert.ok(v.find({ text: '1 failed' }))
  assert.ok(!/Cannot reach the agent/.test(summary()), summary())
  assert.deepEqual(v.errors, [])
  assert.deepEqual(v.warnings, [])
  await v.unmount()
})

test('a log request that fails shows its error', async () => {
  const host = mockHost({
    requests: {
      'fleet.get': view([crowpcDev]),
      'unit.logs': () => {
        throw hostError('unavailable', 'HTTP 404: no such unit')
      }
    }
  })
  const v = await mount(panel, { host })
  await v.selectRows({ role: 'grid' }, ['orca-serve.service'])
  assert.ok(v.find({ text: 'HTTP 404: no such unit' }), v.summary().join('\n'))
  assert.deepEqual(v.errors, [])
  assert.deepEqual(v.warnings, [])
  await v.unmount()
})

test('a controllable unit has a Restart button that reports the outcome', async () => {
  const asked: unknown[] = []
  const host = mockHost({
    requests: {
      'fleet.get': view([crowpcDev]),
      'unit.logs': (input) => ({ unit: input.unit, lines: logLines }),
      'unit.restart': (input) => {
        asked.push(input)
        return { unit: input.unit, action: 'restart', job: '/org/freedesktop/systemd1/job/7', result: 'done' }
      }
    }
  })
  const v = await mount(panel, { host })
  const summary = () => v.summary().join('\n')
  // Not controllable: no button.
  await v.selectRows({ role: 'grid' }, ['orca-serve.service'])
  assert.ok(!v.find({ role: 'button', text: 'Restart orca-serve.service' }), summary())
  await v.selectRows({ role: 'grid' }, ['mercado-merge.service'])
  const button = { role: 'button' as const, text: 'Restart mercado-merge.service' }
  assert.ok(v.find(button), summary())
  await v.press(button)
  assert.deepEqual(asked, [{ machine: 'crowpc-dev', unit: 'mercado-merge.service' }])
  assert.ok(v.find({ text: 'Restarted mercado-merge.service.' }), summary())
  assert.deepEqual(v.errors, [])
  assert.deepEqual(v.warnings, [])
  await v.unmount()
})

test('a refused restart shows the reason', async () => {
  const host = mockHost({
    requests: {
      'fleet.get': view([crowpcDev]),
      'unit.logs': (input) => ({ unit: input.unit, lines: logLines }),
      'unit.restart': () => {
        throw hostError('unavailable', 'HTTP 403: systemd refused: Access denied')
      }
    }
  })
  const v = await mount(panel, { host })
  await v.selectRows({ role: 'grid' }, ['mercado-chileautos.timer'])
  await v.press({ role: 'button', text: 'Restart mercado-chileautos.timer' })
  assert.ok(
    v.find({ text: 'Restart failed: HTTP 403: systemd refused: Access denied' }),
    v.summary().join('\n')
  )
  await v.unmount()
})

test('restartOutcome says whether the job finished', () => {
  const r = { unit: 'x.service', action: 'restart' as const, job: '/j/1' }
  assert.equal(panel.restartOutcome({ ...r, result: 'done' }), 'Restarted x.service.')
  assert.equal(panel.restartOutcome({ ...r, result: 'failed' }), 'Restart of x.service ended: failed.')
  assert.equal(panel.restartOutcome(r), 'Restart of x.service queued; still running.')
})

test('formatLogs keeps the newest 64 KiB', () => {
  const long = Array.from({ length: 2000 }, (_, i) => ({ ...logLines[0], message: `${i} ${'x'.repeat(60)}` }))
  const text = panel.formatLogs(long)
  assert.ok(text.length <= 64 * 1024)
  assert.ok(text.endsWith('x'.repeat(60)))
  assert.match(text, /1999 x/)
})
