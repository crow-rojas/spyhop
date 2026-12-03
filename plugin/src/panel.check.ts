// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// `orca plugin check plugin` (and `orca plugin shot plugin --scenario <name>`) renders the panel
// once per scenario. `requests` stands in for the worker, which would otherwise poll an agent.
import { defineCheck } from 'orca/testing'
import { demoFleet } from './fixtures'

const seedUrl = 'https://crowpc-dev.tailnet.ts.net'
const fleet = (machines: SpyhopFleetEntry[], error: string | null = null) => ({
  'fleet.get': { seedUrl, fetchedAt: Date.now() - 12_000, error, machines }
})

export default defineCheck({
  empty: {
    requests: { 'fleet.get': { seedUrl: null, fetchedAt: null, error: null, machines: [] } }
  },
  fleet: { settings: { seedUrl }, requests: fleet(demoFleet) },
  oneMachine: { settings: { seedUrl }, requests: fleet([demoFleet[0]]) },
  windows: { settings: { seedUrl }, requests: fleet([demoFleet[1]]) },
  agentDown: { settings: { seedUrl }, requests: fleet([], 'no answer in 5 s') }
})
