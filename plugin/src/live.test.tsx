// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// Against a real agent: TREILE_LIVE_URL=http://127.0.0.1:7307 orca plugin test plugin
// Skipped without it (CI). Runs the real worker with real fetch, then the panel on its answers.
import { assert, mockHost, mount, mountWorker, test } from 'orca/testing'
import * as main from '../worker/main'
import * as panel from './panel'

const url = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env
  .TREILE_LIVE_URL

if (url) test('live: the worker polls the agent and the panel draws it', async () => {
  const host = mockHost({ settings: { seedUrl: url } })
  const worker = await mountWorker(main, { host })
  const view = await worker.request('fleet.get')
  assert.equal(view.error, null)
  const bar = host.callsOf('statusBar.update').at(-1) as { tone: string; tooltip: string } | undefined
  assert.ok(bar, 'the worker sets the status bar item')
  console.log(`live: status bar ${bar.tone}: ${bar.tooltip.replace(/\n/g, ' ')}`)
  console.log(`live: notifications ${JSON.stringify(host.callsOf('notifications.show'))}`)
  const me = view.machines[0]
  assert.ok(me.reachable && me.machine, JSON.stringify(me))
  console.log(`live: ${me.name}: ${me.machine.units.length} units, ${me.machine.units.filter((u) => u.failed).length} failed`)

  const first = me.machine.units.find((u) => u.manager === 'user') ?? me.machine.units[0]
  const logs = await worker.request('unit.logs', { machine: me.name, unit: first.name, lines: 5 })
  console.log(`live: ${logs.unit}: ${logs.lines.length} log lines`)

  const v = await mount(panel, {
    host: mockHost({
      requests: {
        'fleet.get': view,
        'unit.logs': (input) => worker.request('unit.logs', input)
      }
    })
  })
  await v.selectRows({ role: 'grid' }, [first.name])
  console.log(v.summary().map((l) => `live: ${l}`).join('\n'))
  assert.ok(v.find({ type: 'CodeView' }), v.summary().join('\n'))
  assert.deepEqual(v.errors, [])
  await v.unmount()
  await worker.deactivate()
})
