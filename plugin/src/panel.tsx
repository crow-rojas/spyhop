// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// The Spyhop sidebar panel, designed for a 320-400 px right sidebar (docs/panel-design.md):
// fleet -> machine -> unit, each a drill-in with a back button. Problems come first everywhere;
// a service and its timer are one row; logs live in the unit's detail. Panels have no network:
// everything comes from worker/main.ts over plugin.request.
import {
  atom,
  Badge,
  Button,
  Callout,
  CodeView,
  Collapsible,
  EmptyState,
  IconButton,
  List,
  ListItem,
  plugin,
  read,
  RelativeTime,
  Row,
  set,
  Skeleton,
  Stack,
  Switch,
  Text,
  type IconName,
  type PanelContext
} from 'orca'
import {
  failure,
  formatLogs,
  logUnit,
  machineFacts,
  msOf,
  needsAttention,
  rows,
  summary,
  type Status,
  type UnitRow
} from './model'
import './protocol'

/** A short reason for an unreachable machine in a list; its own view shows the full error. */
export function shortError(error: string | undefined): string {
  if (!error) return 'unreachable'
  if (/refused/i.test(error)) return 'unreachable: connection refused'
  if (/timed? ?out|no answer/i.test(error)) return 'unreachable: no answer'
  if (/dns|resolve|not known|no such host/i.test(error)) return 'unreachable: name not found'
  if (/HTTP 403/.test(error)) return 'refused: login not allowed'
  return error.length > 48 ? `${error.slice(0, 47)}…` : error
}

/** Log lines fetched for a unit's detail; "Show more" asks for the agent's maximum we use. */
const LOG_LINES = 60
const MORE_LOG_LINES = 400

type Nav = { view: 'fleet' } | { view: 'machine'; machine: string } | { view: 'unit'; machine: string; row: string }

const view = atom<SpyhopFleetView | null>(null)
/** Where the panel is; memory only, so a reopened panel starts at the overview. */
const nav = atom<Nav>({ view: 'fleet' })
const wrap = atom('wrap', false, { persist: 'plugin' })
const logs = atom<{ key: string; lines: number; text: string; error: string | null } | null>(null)
/** The last restart asked from this panel, keyed `machine/unit`. */
const action = atom<{ key: string; state: 'running' | 'done' | 'error'; text: string } | null>(null)

export function setup(ctx: PanelContext): void {
  ctx.subscriptions.push(plugin.on('fleet.changed', (next) => set(view, next)))
  void plugin.request('fleet.get').then((next) => set(view, next))
}

async function refresh(): Promise<void> {
  set(view, await plugin.request('fleet.refresh'))
}

function go(next: Nav): void {
  set(nav, next)
  if (next.view === 'unit') void loadLogs(next.machine, next.row, LOG_LINES)
}

async function loadLogs(machine: string, rowKey: string, lines: number): Promise<void> {
  const entry = read(view)?.machines.find((m) => m.name === machine)
  const row = entry?.machine ? rows(entry.machine.units, Date.now()).find((r) => r.key === rowKey) : undefined
  const unit = row ? logUnit(row) : undefined
  const key = `${machine}/${rowKey}`
  if (!unit) {
    set(logs, null)
    return
  }
  set(logs, { key, lines, text: '', error: null })
  try {
    const answer = await plugin.request('unit.logs', { machine, unit: unit.name, lines })
    if (read(logs)?.key === key) set(logs, { key, lines, text: formatLogs(answer.lines, Date.now()), error: null })
  } catch (error) {
    set(logs, { key, lines, text: '', error: error instanceof Error ? error.message : String(error) })
  }
}

async function restart(machine: string, rowKey: string, unit: string): Promise<void> {
  const key = `${machine}/${unit}`
  set(action, { key, state: 'running', text: `Restarting…` })
  try {
    const answer = await plugin.request('unit.restart', { machine, unit })
    set(action, { key, state: 'done', text: restartOutcome(answer) })
  } catch (error) {
    set(action, { key, state: 'error', text: `Restart failed: ${error instanceof Error ? error.message : String(error)}` })
  }
  // The log now ends with the restart.
  const current = read(nav)
  if (current.view === 'unit' && current.machine === machine && current.row === rowKey) {
    void loadLogs(machine, rowKey, read(logs)?.lines ?? LOG_LINES)
  }
}

export function restartOutcome(r: SpyhopUnitActionResult): string {
  if (r.result === undefined) return `Restart of ${r.unit} queued; still running.`
  if (r.result === 'done') return `Restarted ${r.unit}.`
  return `Restart of ${r.unit} ended: ${r.result}.`
}

const ICON: Record<Status, IconName> = {
  failed: 'error',
  overdue: 'warning',
  running: 'play',
  scheduled: 'calendar',
  idle: 'pause',
  disabled: 'close'
}

const TONE: Record<Status, 'danger' | 'warning' | 'success' | 'neutral' | 'accent'> = {
  failed: 'danger',
  overdue: 'warning',
  running: 'accent',
  scheduled: 'success',
  idle: 'neutral',
  disabled: 'neutral'
}

/** The second line of a row: what matters about it now, with times Orca keeps current. */
function RowLine({ row }: { row: UnitRow }) {
  const t = row.timer ?? (row.other?.manager === 'task' ? row.other : undefined)
  const next = msOf(t?.next_elapse_usec)
  const last = msOf(t?.last_trigger_usec)
  const since = msOf((row.service ?? row.other)?.active_enter_usec)
  switch (row.status) {
    case 'failed':
      return (
        <Text size="xs" tone="danger">
          {`failed: ${failure(row)}`}
          {last !== undefined ? (
            <>
              {' · '}
              <RelativeTime at={last} format="short" tone="danger" />
            </>
          ) : null}
        </Text>
      )
    case 'overdue':
      return (
        <Text size="xs" tone="warning">
          {'overdue · was due '}
          {next !== undefined ? <RelativeTime at={next} format="short" tone="warning" /> : null}
        </Text>
      )
    case 'running':
      return (
        <Text size="xs" muted>
          {'running'}
          {since !== undefined ? (
            <>
              {' · since '}
              <RelativeTime at={since} format="short" muted />
            </>
          ) : null}
        </Text>
      )
    case 'scheduled':
      return (
        <Text size="xs" muted>
          {next !== undefined && next <= Date.now() ? (
            'due now'
          ) : next !== undefined ? (
            <>
              {'next '}
              <RelativeTime at={next} format="short" muted />
            </>
          ) : (
            'waiting'
          )}
          {last !== undefined ? (
            <>
              {' · last '}
              <RelativeTime at={last} format="short" muted />
            </>
          ) : null}
        </Text>
      )
    case 'disabled':
      return (
        <Text size="xs" muted>
          disabled
        </Text>
      )
    default:
      return (
        <Text size="xs" muted>
          {'idle'}
          {since !== undefined ? (
            <>
              {' · last active '}
              <RelativeTime at={since} format="short" muted />
            </>
          ) : null}
        </Text>
      )
  }
}

function UnitList({ label, machine, items }: { label: string; machine: string; items: UnitRow[] }) {
  return (
    <List label={label}>
      {items.map((r) => (
        <ListItem key={r.key} title={r.label} icon={ICON[r.status]} onPress={() => go({ view: 'unit', machine, row: r.key })}>
          <RowLine row={r} />
        </ListItem>
      ))}
    </List>
  )
}

function SectionTitle({ children, count }: { children: string; count?: number }) {
  return (
    <Text size="xs" weight="semibold" muted>
      {count === undefined ? children.toUpperCase() : `${children.toUpperCase()} · ${count}`}
    </Text>
  )
}

/** Title, "updated 12s ago" and a refresh button. */
function Header({ back, title }: { back?: { label: string; to: Nav }; title?: string }) {
  const v = read(view)
  return (
    <Row justify="between" align="center">
      {back ? (
        <Button variant="ghost" size="sm" onPress={() => go(back.to)}>
          {`‹ ${back.label}`}
        </Button>
      ) : (
        <Text weight="semibold">{title ?? 'Fleet'}</Text>
      )}
      <Row gap="xs" align="center">
        {v?.fetchedAt ? (
          <Text size="xs" muted>
            <RelativeTime at={Math.min(v.fetchedAt, Date.now()) - 1000} format="short" muted />
          </Text>
        ) : null}
        <IconButton icon="refresh" label="Refresh now" variant="ghost" size="sm" onPress={refresh} />
      </Row>
    </Row>
  )
}

function Dot({ tone }: { tone: 'success' | 'warning' | 'danger' | 'neutral' }) {
  return <Text tone={tone === 'neutral' ? undefined : tone} muted={tone === 'neutral'}>●</Text>
}

function FleetView({ v }: { v: SpyhopFleetView }) {
  const now = Date.now()
  const attention = v.machines.flatMap((m) =>
    m.machine ? rows(m.machine.units, now).filter(needsAttention).map((r) => ({ machine: m.name, r })) : []
  )
  const down = v.machines.filter((m) => !m.reachable).length
  const facts = [`${v.machines.length} machine${v.machines.length === 1 ? '' : 's'}`]
  if (down > 0) facts.push(`${down} unreachable`)
  if (attention.length > 0) facts.push(`${attention.length} need${attention.length === 1 ? 's' : ''} attention`)
  return (
    <Stack gap="md">
      <Stack gap="xs">
        <Header title="Fleet" />
        <Text size="xs" muted>
          {facts.join(' · ')}
        </Text>
      </Stack>
      {v.error ? (
        <Callout tone="danger" title="The agent does not answer">
          <Text size="sm">{v.error}</Text>
        </Callout>
      ) : null}
      {attention.length > 0 ? (
        <Stack gap="xs">
          <SectionTitle>Needs attention</SectionTitle>
          <List label="Needs attention">
            {attention.map(({ machine, r }) => (
              <ListItem
                key={`${machine}/${r.key}`}
                title={r.label}
                icon={ICON[r.status]}
                onPress={() => go({ view: 'unit', machine, row: r.key })}
              >
                <Text size="xs" muted>
                  {machine}
                </Text>
                <RowLine row={r} />
              </ListItem>
            ))}
          </List>
        </Stack>
      ) : null}
      <Stack gap="xs">
        <SectionTitle>Machines</SectionTitle>
        <List label="Machines">
          {v.machines.map((m) => {
            const s = summary(m, now)
            return (
              <ListItem
                key={m.name}
                title={m.name}
                icon={s.tone === 'success' ? 'check' : s.tone === 'danger' ? 'error' : 'warning'}
                onPress={() => go({ view: 'machine', machine: m.name })}
              >
                <Text size="xs" muted>
                  <Dot tone={s.tone} /> {m.machine ? `${s.text} · ${m.machine.os}` : shortError(m.error)}
                </Text>
              </ListItem>
            )
          })}
        </List>
      </Stack>
    </Stack>
  )
}

function MachineView({ entry, single }: { entry: SpyhopFleetEntry; single: boolean }) {
  const now = Date.now()
  const back = single ? undefined : { label: 'Fleet', to: { view: 'fleet' } as Nav }
  const s = summary(entry, now)
  const head = (
    <Stack gap="xs">
      <Header back={back} title={entry.name} />
      <Row gap="sm" align="center">
        <Text weight="semibold">{entry.name}</Text>
        <Badge tone={s.tone}>{s.text}</Badge>
      </Row>
      {entry.machine ? (
        <Text size="xs" muted>
          {`${machineFacts(entry.machine)} · agent ${entry.machine.version}`}
        </Text>
      ) : null}
    </Stack>
  )
  if (!entry.reachable || !entry.machine) {
    return (
      <Stack gap="md">
        {head}
        <Callout tone="warning" title="No answer from its agent">
          <Text size="sm">{entry.error ?? 'The agent did not answer the last poll.'}</Text>
        </Callout>
      </Stack>
    )
  }
  const m = entry.machine
  const all = rows(m.units, now)
  const attention = all.filter(needsAttention)
  const tasks = all.filter((r) => !needsAttention(r) && r.other?.manager === 'task')
  const active = all.filter((r) => !needsAttention(r) && r.other?.manager !== 'task' && (r.status === 'running' || r.status === 'scheduled'))
  const quiet = all.filter((r) => !needsAttention(r) && r.other?.manager !== 'task' && (r.status === 'idle' || r.status === 'disabled'))
  const game = m.game_mode
  return (
    <Stack gap="md">
      {head}
      {(m.errors ?? []).map((e) => (
        <Callout key={e} tone="warning" title="Partial data">
          <Text size="sm">{e}</Text>
        </Callout>
      ))}
      {game?.state === 'on' ? (
        <Callout tone="warning" title="Game mode is on">
          <Text size="sm">{`${game.paused.length} paused until the game ends.`}</Text>
        </Callout>
      ) : null}
      {all.length === 0 ? (
        <EmptyState title="No watched units" description="This machine's fleet.toml section watches no units or tasks." icon="layers" />
      ) : null}
      {attention.length > 0 ? (
        <Stack gap="xs">
          <SectionTitle count={attention.length}>Needs attention</SectionTitle>
          <UnitList label="Needs attention" machine={entry.name} items={attention} />
        </Stack>
      ) : null}
      {active.length > 0 ? (
        <Stack gap="xs">
          <SectionTitle count={active.length}>Timers and services</SectionTitle>
          <UnitList label="Timers and services" machine={entry.name} items={active} />
        </Stack>
      ) : null}
      {tasks.length > 0 ? (
        <Stack gap="xs">
          <SectionTitle count={tasks.length}>Scheduled tasks</SectionTitle>
          <UnitList label="Scheduled tasks" machine={entry.name} items={tasks} />
        </Stack>
      ) : null}
      {quiet.length > 0 ? (
        <Collapsible title={`Idle · ${quiet.length}`} defaultOpen={false}>
          <UnitList label="Idle" machine={entry.name} items={quiet} />
        </Collapsible>
      ) : null}
    </Stack>
  )
}

function Fact({ name, children }: { name: string; children: unknown }) {
  return (
    <Row gap="sm">
      <Text size="xs" muted>
        {name}
      </Text>
      <Text size="xs">{children as string}</Text>
    </Row>
  )
}

function unitFact(u: SpyhopUnit): string {
  const state = `${u.active_state} (${u.sub_state})`
  return u.result && u.result !== 'success' ? `${state} · ${u.result}` : state
}

function UnitView({ entry, row }: { entry: SpyhopFleetEntry; row: UnitRow }) {
  const shown = read(logs)
  const key = `${entry.name}/${row.key}`
  const unit = logUnit(row)
  const restartable = row.service?.controllable ? row.service : undefined
  const last = read(action)
  const act = last && restartable && last.key === `${entry.name}/${restartable.name}` ? last : null
  const t = row.timer
  const next = msOf(t?.next_elapse_usec)
  const lastRun = msOf(t?.last_trigger_usec)
  const isTask = row.other?.manager === 'task'
  const description = (row.service ?? row.timer ?? row.other)?.description
  return (
    <Stack gap="md">
      <Stack gap="xs">
        <Header back={{ label: entry.name, to: { view: 'machine', machine: entry.name } }} />
        <Row gap="sm" align="center">
          <Text weight="semibold" truncate>
            {row.label}
          </Text>
          <Badge tone={TONE[row.status] === 'accent' ? 'accent' : TONE[row.status]}>{row.status}</Badge>
        </Row>
        {description && description !== unit?.name ? (
          <Text size="xs" muted truncate>
            {description}
          </Text>
        ) : null}
      </Stack>
      <Stack gap="xs">
        {row.service ? <Fact name="Service">{unitFact(row.service)}</Fact> : null}
        {row.other ? <Fact name={isTask ? 'Task' : 'Unit'}>{unitFact(row.other)}</Fact> : null}
        {t ? <Fact name="Timer">{unitFact(t)}</Fact> : null}
        {next !== undefined || lastRun !== undefined ? (
          <Text size="xs" muted>
            {next !== undefined ? (
              <>
                {'Next run '}
                <RelativeTime at={next} format="long" muted />
              </>
            ) : null}
            {next !== undefined && lastRun !== undefined ? ' · ' : null}
            {lastRun !== undefined ? (
              <>
                {'last '}
                <RelativeTime at={lastRun} format="long" muted />
              </>
            ) : null}
          </Text>
        ) : null}
      </Stack>
      {restartable ? (
        <Stack gap="xs">
          <Row gap="sm" align="center">
            <Button
              variant="outline"
              tone="warning"
              size="sm"
              icon="refresh"
              disabled={act?.state === 'running'}
              onPress={() => restart(entry.name, row.key, restartable.name)}
            >
              Restart
            </Button>
            <Text size="xs" muted truncate>
              {restartable.name}
            </Text>
          </Row>
          {act ? (
            <Text size="xs" tone={act.state === 'error' ? 'danger' : undefined} muted={act.state !== 'error'}>
              {act.text}
            </Text>
          ) : null}
        </Stack>
      ) : null}
      {isTask ? (
        <Text size="xs" muted>
          Scheduled tasks have no journal; their log files are not read yet.
        </Text>
      ) : unit ? (
        <Stack gap="xs">
          <Row justify="between" align="center">
            <Text size="xs" weight="semibold" muted>
              {`LOG · ${unit.name}`}
            </Text>
            <Switch label="Wrap" checked={read(wrap)} onChange={(on) => set(wrap, on)} />
          </Row>
          {shown?.key !== key ? (
            <Skeleton shape="block" label="Loading the log" />
          ) : shown.error ? (
            <Callout tone="danger" title="Cannot read the log">
              <Text size="sm">{shown.error}</Text>
            </Callout>
          ) : shown.text === '' && shown.lines > 0 ? (
            <Skeleton shape="block" label="Loading the log" />
          ) : (
            <CodeView code={shown.text || '(no lines)'} wrap={read(wrap)} maxHeight="lg" />
          )}
          {shown?.key === key && !shown.error && shown.lines < MORE_LOG_LINES ? (
            <Button variant="ghost" size="sm" onPress={() => loadLogs(entry.name, row.key, MORE_LOG_LINES)}>
              {`Show ${MORE_LOG_LINES} lines`}
            </Button>
          ) : null}
        </Stack>
      ) : null}
    </Stack>
  )
}

export default function Panel() {
  const v = read(view)
  if (v === null) {
    return (
      <Stack gap="sm">
        <Skeleton shape="text" lines={1} label="Loading the fleet" />
        <Skeleton shape="block" label="Loading the fleet" />
      </Stack>
    )
  }
  if (v.seedUrl === null) {
    return (
      <EmptyState
        title="Connect an agent"
        description="Set Agent URL in Settings → Plugins → Spyhop to a machine's serve URL, such as https://crowpc-dev.<tailnet>.ts.net."
        icon="plug"
      />
    )
  }
  if (v.machines.length === 0) {
    return (
      <Stack gap="md">
        <Header title="Fleet" />
        <Callout tone="danger" title="The agent does not answer">
          <Text size="sm">{v.error ?? 'No answer yet.'}</Text>
        </Callout>
      </Stack>
    )
  }
  const n = read(nav)
  const single = v.machines.length === 1
  const machine = n.view === 'fleet' ? (single ? v.machines[0] : undefined) : v.machines.find((m) => m.name === n.machine)
  if (n.view === 'unit' && machine?.machine) {
    const row = rows(machine.machine.units, Date.now()).find((r) => r.key === n.row)
    if (row) return <UnitView entry={machine} row={row} />
  }
  if (machine) return <MachineView entry={machine} single={single} />
  return <FleetView v={v} />
}
