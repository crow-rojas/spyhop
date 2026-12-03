// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// The Spyhop sidebar panel: a tab per machine, its watched units, and the selected unit's log.
// Panels have no network; everything comes from worker/main.ts over plugin.request.
import {
  atom,
  Badge,
  Button,
  Callout,
  CodeView,
  EmptyState,
  plugin,
  read,
  Row,
  set,
  Spinner,
  Stack,
  Tab,
  Table,
  Tabs,
  Text,
  type PanelContext,
  type TableRow
} from 'orca'
import './protocol'

/** CodeView cap (spec §12). */
const MAX_LOG_BYTES = 64 * 1024

const view = atom<SpyhopFleetView | null>(null)
const tab = atom('tab', '', { persist: 'plugin' })
/** `machine/unit` of the selected row; null when none. */
const selected = atom<{ machine: string; unit: string } | null>(null)
const logs = atom<{ key: string; text: string; error: string | null } | null>(null)
/** The last restart asked from this panel, keyed `machine/unit`. */
const action = atom<{ key: string; state: 'running' | 'done' | 'error'; text: string } | null>(null)

export function setup(ctx: PanelContext): void {
  ctx.subscriptions.push(plugin.on('fleet.changed', (next) => set(view, next)))
  void plugin.request('fleet.get').then((next) => set(view, next))
}

async function refresh(): Promise<void> {
  set(view, await plugin.request('fleet.refresh'))
}

async function showLogs(machine: string, unit: string): Promise<void> {
  const key = `${machine}/${unit}`
  set(selected, { machine, unit })
  set(logs, { key, text: '', error: null })
  try {
    const answer = await plugin.request('unit.logs', { machine, unit, lines: 200 })
    if (read(selected)?.machine === machine && read(selected)?.unit === unit) {
      set(logs, { key, text: formatLogs(answer.lines), error: null })
    }
  } catch (error) {
    set(logs, { key, text: '', error: error instanceof Error ? error.message : String(error) })
  }
}

async function restart(machine: string, unit: string): Promise<void> {
  const key = `${machine}/${unit}`
  set(action, { key, state: 'running', text: `Restarting ${unit}…` })
  try {
    const answer = await plugin.request('unit.restart', { machine, unit })
    set(action, { key, state: 'done', text: restartOutcome(answer) })
  } catch (error) {
    set(action, {
      key,
      state: 'error',
      text: `Restart failed: ${error instanceof Error ? error.message : String(error)}`
    })
  }
  // The log now ends with the restart.
  if (read(selected)?.machine === machine && read(selected)?.unit === unit) void showLogs(machine, unit)
}

export function restartOutcome(r: SpyhopUnitActionResult): string {
  if (r.result === undefined) return `Restart of ${r.unit} queued; still running.`
  if (r.result === 'done') return `Restarted ${r.unit}.`
  return `Restart of ${r.unit} ended: ${r.result}.`
}

export function formatLogs(lines: SpyhopLogLine[]): string {
  const text = lines
    .map((l) => {
      const time = new Date(l.time_usec / 1000).toISOString().replace('T', ' ').slice(0, 19)
      const who = l.identifier ? `${l.identifier}${l.pid ? `[${l.pid}]` : ''}: ` : ''
      return `${time} ${who}${l.message}`
    })
    .join('\n')
  // Keep the newest lines when over the cap.
  return text.length > MAX_LOG_BYTES ? text.slice(text.length - MAX_LOG_BYTES) : text
}

function usecToMs(usec: number | undefined): number | null {
  return usec === undefined ? null : Math.floor(usec / 1000)
}

export function unitState(u: SpyhopUnit): string {
  const state = `${u.active_state} (${u.sub_state})`
  if (!u.failed) return state
  return u.result && u.result !== 'success' ? `FAILED: ${u.result}` : `FAILED: ${state}`
}

function unitRows(machine: SpyhopMachine): TableRow[] {
  return machine.units.map((u) => {
    const last = usecToMs(u.last_trigger_usec ?? u.active_enter_usec)
    const next = usecToMs(u.next_elapse_usec)
    return {
      key: u.name,
      cells: {
        unit: u.name,
        state: unitState(u),
        last: last === null ? '' : { type: 'relative', at: last, format: 'short' },
        next: next === null ? '' : { type: 'relative', at: next, format: 'short' }
      }
    }
  })
}

const COLUMNS = [
  { key: 'unit', label: 'Unit', width: 'auto', minWidth: 'md' },
  { key: 'state', label: 'State', width: 'md' },
  { key: 'last', label: 'Last run', width: 'sm', hideBelow: 'sm' },
  { key: 'next', label: 'Next run', width: 'sm', hideBelow: 'md' }
] as const

function MachineView({ entry }: { entry: SpyhopFleetEntry }) {
  if (!entry.reachable || !entry.machine) {
    return (
      <Callout tone="warning" title={`${entry.name} is unreachable`}>
        <Text>{entry.error ?? 'No answer from its agent.'}</Text>
      </Callout>
    )
  }
  const machine = entry.machine
  const failed = machine.units.filter((u) => u.failed).length
  const sel = read(selected)
  const shown = read(logs)
  const selectedHere = sel && sel.machine === entry.name ? sel.unit : null
  const selectedUnit = selectedHere ? machine.units.find((u) => u.name === selectedHere) : undefined
  const last = read(action)
  const act = last && selectedHere && last.key === `${entry.name}/${selectedHere}` ? last : null
  return (
    <Stack gap="sm">
      <Row gap="xs">
        <Badge tone={failed > 0 ? 'danger' : 'success'}>
          {failed > 0 ? `${failed} failed` : 'all ok'}
        </Badge>
        <Text muted size="xs">
          {machine.units.length} units · {machine.os} · agent {machine.version}
        </Text>
      </Row>
      {(machine.errors ?? []).map((e) => (
        <Callout key={e} tone="warning" title="Partial data">
          <Text>{e}</Text>
        </Callout>
      ))}
      <Table
        label={`Units on ${entry.name}`}
        columns={COLUMNS}
        rows={unitRows(machine)}
        selectionMode="single"
        selected={selectedHere ? [selectedHere] : []}
        emptyText="No watched units are loaded."
        maxHeight="md"
        onSelectionChange={({ keys }) => {
          if (keys[0]) void showLogs(entry.name, keys[0])
        }}
      />
      {selectedUnit?.controllable && selectedUnit.manager !== 'task' ? (
        <Row gap="sm">
          <Button
            variant="outline"
            tone="warning"
            icon="refresh"
            disabled={act?.state === 'running'}
            onPress={() => restart(entry.name, selectedUnit.name)}
          >
            {`Restart ${selectedUnit.name}`}
          </Button>
          {act ? (
            <Text size="xs" tone={act.state === 'error' ? 'danger' : undefined} muted={act.state !== 'error'}>
              {act.text}
            </Text>
          ) : null}
        </Row>
      ) : null}
      {selectedUnit?.manager === 'task' ? (
        <Text muted size="xs">
          {`${selectedUnit.name} is a scheduled task: it has no journal, and its log file is not read yet.`}
        </Text>
      ) : selectedHere && shown?.key === `${entry.name}/${selectedHere}` ? (
        shown.error ? (
          <Callout tone="danger" title={`Logs of ${selectedHere}`}>
            <Text>{shown.error}</Text>
          </Callout>
        ) : (
          <CodeView label={`Logs of ${selectedHere}`} code={shown.text || '(loading)'} wrap maxHeight="lg" />
        )
      ) : (
        <Text muted size="xs">
          Select a unit to see its last 200 log lines.
        </Text>
      )}
    </Stack>
  )
}

export default function Panel() {
  const v = read(view)
  if (v === null) return <Spinner label="Loading the fleet" />
  if (v.seedUrl === null) {
    return (
      <EmptyState
        title="No agent URL"
        description="Set Agent URL in Settings → Plugins → Spyhop to a machine's serve URL, such as https://crowpc-dev.<tailnet>.ts.net."
        icon="settings"
      />
    )
  }
  const current = v.machines.some((m) => m.name === read(tab)) ? read(tab) : (v.machines[0]?.name ?? '')
  return (
    <Stack gap="md">
      <Row justify="between">
        <Text muted size="xs">
          {v.seedUrl}
        </Text>
        <Button variant="ghost" onPress={refresh}>
          Refresh
        </Button>
      </Row>
      {v.error ? (
        <Callout tone="danger" title="Cannot reach the agent">
          <Text>{v.error}</Text>
        </Callout>
      ) : null}
      {v.machines.length > 0 ? (
        <Tabs label="Machines" value={current} onChange={(value) => set(tab, value)}>
          {v.machines.map((entry) => (
            <Tab key={entry.name} value={entry.name} label={entry.name}>
              <MachineView entry={entry} />
            </Tab>
          ))}
        </Tabs>
      ) : null}
    </Stack>
  )
}
