// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// Runs worker/main.ts's activate(orca) over a mock host, with `fetch` stubbed as the agent.
import { afterEach, assert, mockHost, mountWorker, test } from 'orca/testing'
import * as main from '../worker/main'
import { fleet, logLines } from './fixtures'

const realFetch = globalThis.fetch
afterEach(() => {
  globalThis.fetch = realFetch
})

/** Stubs fetch with `routes` (exact URL -> [status, body]) and records the URLs asked. */
function agent(routes: Record<string, [number, unknown]>): string[] {
  const asked: string[] = []
  globalThis.fetch = (async (input: string | URL) => {
    const url = String(input)
    asked.push(url)
    const route = routes[url]
    if (!route) throw new TypeError('fetch failed', { cause: new Error('connect ECONNREFUSED') })
    return new Response(JSON.stringify(route[1]), { status: route[0], headers: { 'content-type': 'application/json' } })
  }) as typeof fetch
  return asked
}

test('normalizeUrl accepts only http(s) origins', () => {
  assert.equal(main.normalizeUrl('https://crowpc-dev.tailnet.ts.net/'), 'https://crowpc-dev.tailnet.ts.net')
  assert.equal(main.normalizeUrl(' http://127.0.0.1:7307/api '), 'http://127.0.0.1:7307')
  for (const bad of ['', 'crowpc-dev', 'file:///etc/passwd', 'javascript:alert(1)', 42, null]) {
    assert.equal(main.normalizeUrl(bad), null, String(bad))
  }
})

test('without a seed URL it reports that and fetches nothing', async () => {
  const asked = agent({})
  const worker = await mountWorker(main, { host: mockHost() })
  const view = await worker.request('fleet.get')
  assert.deepEqual(view, { seedUrl: null, fetchedAt: null, error: null, machines: [] })
  assert.deepEqual(asked, [])
  await worker.deactivate()
})

test('polls the fleet from the seed URL and posts it to panels', async () => {
  const asked = agent({ 'http://127.0.0.1:7307/api/v1/fleet': [200, fleet] })
  const worker = await mountWorker(main, { host: mockHost({ settings: { seedUrl: 'http://127.0.0.1:7307/' } }) })
  const view = await worker.request('fleet.get')
  assert.equal(view.seedUrl, 'http://127.0.0.1:7307')
  assert.equal(view.error, null)
  assert.equal(view.machines[0].name, 'crowpc-dev')
  // A second get within the poll interval answers from memory.
  await worker.request('fleet.get')
  assert.deepEqual(asked, ['http://127.0.0.1:7307/api/v1/fleet'])
  assert.equal(worker.posts.at(-1)?.event, 'fleet.changed')
  assert.deepEqual(worker.refusals, [])
  await worker.deactivate()
})

test('a refused or unreachable agent becomes an error, keeping the last machines', async () => {
  agent({ 'https://a.ts.net/api/v1/fleet': [200, fleet] })
  const worker = await mountWorker(main, { host: mockHost({ settings: { seedUrl: 'https://a.ts.net' } }) })
  await worker.request('fleet.get')
  agent({ 'https://a.ts.net/api/v1/fleet': [403, { error: 'not an allowed Tailscale login' }] })
  let view = await worker.request('fleet.refresh')
  assert.equal(view.error, 'HTTP 403: not an allowed Tailscale login')
  assert.equal(view.machines.length, 1)
  agent({})
  view = await worker.request('fleet.refresh')
  assert.equal(view.error, 'fetch failed (connect ECONNREFUSED)')
  await worker.deactivate()
})

test('unit logs go to the seed for the answering machine, with the unit name encoded', async () => {
  const asked = agent({
    'http://127.0.0.1:7307/api/v1/fleet': [200, fleet],
    'http://127.0.0.1:7307/api/v1/units/user%3Aci-node.service/logs?lines=200': [
      200,
      { unit: 'user:ci-node.service', lines: logLines }
    ]
  })
  const worker = await mountWorker(main, { host: mockHost({ settings: { seedUrl: 'http://127.0.0.1:7307' } }) })
  await worker.request('fleet.get')
  const logs = await worker.request('unit.logs', { machine: 'crowpc-dev', unit: 'user:ci-node.service' })
  assert.equal(logs.lines.length, 2)
  assert.equal(asked.length, 2)

  await assert.rejects(worker.request('unit.logs', { machine: 'ghost', unit: 'x.service' }), /unknown machine/)
  await assert.rejects(
    worker.request('unit.logs', { machine: 'crowpc-dev', unit: 'sshd.service' }),
    /ECONNREFUSED|fetch failed/
  )
  await worker.deactivate()
})
