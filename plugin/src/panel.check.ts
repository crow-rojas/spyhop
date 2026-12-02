// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// `orca plugin check plugin` renders the panel once per scenario. `requests` stands in for the
// worker, which would otherwise poll a real agent.
import { defineCheck } from 'orca/testing'
import { crowpcDev } from './fixtures'

const seedUrl = 'https://crowpc-dev.tailnet.ts.net'

export default defineCheck({
  empty: {
    requests: { 'fleet.get': { seedUrl: null, fetchedAt: null, error: null, machines: [] } }
  },
  oneMachine: {
    settings: { seedUrl },
    requests: { 'fleet.get': { seedUrl, fetchedAt: 1, error: null, machines: [crowpcDev] } }
  },
  unreachable: {
    settings: { seedUrl },
    requests: {
      'fleet.get': {
        seedUrl,
        fetchedAt: 1,
        error: 'no answer in 5 s',
        machines: [{ name: 'crowpc-dev', url: seedUrl, reachable: false, error: 'no answer in 5 s' }]
      }
    }
  }
})
