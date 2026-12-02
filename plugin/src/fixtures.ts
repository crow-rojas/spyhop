// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// Agent answers shaped like crowpc-dev's (unit names from docs/spec.md §4), for tests and checks.
import './protocol'

// Relative to the real clock: the worker judges timers against Date.now().
const NOW_USEC = Date.now() * 1000

export function unit(name: string, extra: Partial<SpyhopUnit> = {}): SpyhopUnit {
  return {
    name,
    manager: name.startsWith('user:') ? 'user' : 'system',
    description: name,
    load_state: 'loaded',
    active_state: 'active',
    sub_state: name.endsWith('.timer') ? 'waiting' : 'running',
    result: 'success',
    controllable: name.startsWith('mercado-'),
    failed: false,
    ...extra
  }
}

export const crowpcDev: SpyhopFleetEntry = {
  name: 'crowpc-dev',
  url: 'https://crowpc-dev.tailnet.ts.net',
  reachable: true,
  machine: {
    name: 'crowpc-dev',
    os: 'linux',
    version: '0.0.0',
    units: [
      unit('mercado-chileautos.timer', { next_elapse_usec: NOW_USEC + 600e6, last_trigger_usec: NOW_USEC - 3000e6 }),
      unit('mercado-merge.service', {
        active_state: 'failed',
        sub_state: 'failed',
        result: 'exit-code',
        exec_main_status: 1,
        failed: true
      }),
      unit('orca-serve.service'),
      unit('user:ci-node.timer', { next_elapse_usec: NOW_USEC + 60e6 })
    ]
  }
}

export const fleet = { machines: [crowpcDev] }

export const logLines: SpyhopLogLine[] = [
  { time_usec: NOW_USEC, priority: 6, identifier: 'python3', pid: 4242, message: 'page 1/20: 48 listings', cursor: 's=1' },
  { time_usec: NOW_USEC + 1e6, priority: 3, identifier: 'python3', pid: 4242, message: 'merge failed: no input', cursor: 's=2' }
]
