// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cristóbal Rojas

// The panel <-> worker contract, read by src/panel.tsx and worker/main.ts. The agent's JSON
// shapes mirror crates/spyhop-core/src/api.rs.
export {}

declare global {
  /** One systemd unit, as the agent reports it. */
  type SpyhopUnit = {
    name: string
    /** `task`: a Windows scheduled task (no journal, run/end instead of restart). */
    manager: 'system' | 'user' | 'task'
    description: string
    load_state: string
    active_state: string
    sub_state: string
    result?: string
    exec_main_status?: number
    active_enter_usec?: number
    next_elapse_usec?: number
    last_trigger_usec?: number
    controllable: boolean
    failed: boolean
  }
  type SpyhopMachine = {
    name: string
    os: 'linux' | 'windows' | 'macos'
    version: string
    units: SpyhopUnit[]
    /** CPU, memory, disks (crates/spyhop-core/src/api.rs `Metrics`). */
    metrics?: {
      cpu_percent: number
      cpus: number
      memory_total_bytes: number
      memory_used_bytes: number
      uptime_secs: number
      load_average?: [number, number, number]
    }
    /** Docker containers, when `[docker]` is configured. */
    containers?: { name: string; image: string; state: string; status: string; health?: string }[]
    /** Absent when this machine takes no part in game mode. */
    game_mode?: SpyhopGameMode
    errors?: string[]
  }
  /** `GET /api/v1/game-mode` (spec §9). */
  type SpyhopGameMode = {
    role: 'detector' | 'peer'
    state: 'on' | 'off'
    /** `manual` on the detector while a person's on/off holds; `peer` on a peer under lease. */
    source: 'auto' | 'manual' | 'peer'
    /** The machine that decides. */
    detector?: string
    since_ms?: number
    lease_until_ms?: number
    paused: { kind: 'stop_timer' | 'freeze' | 'end_task'; unit: string }[]
    errors?: string[]
  }
  type SpyhopFleetEntry = {
    name: string
    url: string
    reachable: boolean
    machine?: SpyhopMachine
    error?: string
  }
  type SpyhopLogLine = {
    time_usec: number
    priority?: number
    identifier?: string
    pid?: number
    message: string
    cursor: string
  }
  /** `POST /api/v1/units/{unit}/restart`: the job systemd queued, and its result when it
   *  finished within the agent's wait (absent while it still runs). */
  type SpyhopUnitActionResult = {
    unit: string
    action: 'start' | 'stop' | 'restart'
    job: string
    result?: string
  }
  /** What the panel draws: the last poll, rebuilt from scratch by every poll. */
  type SpyhopFleetView = {
    /** The `seedUrl` setting; null when unset. */
    seedUrl: string | null
    /** When the last poll finished (ms since the epoch); null before the first. */
    fetchedAt: number | null
    /** Why the last poll failed; null when it worked. */
    error: string | null
    machines: SpyhopFleetEntry[]
  }
}

declare module 'orca' {
  interface PluginRequests {
    /** The last poll; polls first when there is none or it is older than the poll interval. */
    'fleet.get': { output: SpyhopFleetView }
    /** Polls now. */
    'fleet.refresh': { output: SpyhopFleetView }
    /** The last `lines` journal lines of a watched unit of one machine. */
    'unit.logs': {
      input: { machine: string; unit: string; lines?: number }
      output: { unit: string; lines: SpyhopLogLine[] }
    }
    /** Restarts a controllable unit through its machine's serve URL, then polls again. */
    'unit.restart': {
      input: { machine: string; unit: string }
      output: SpyhopUnitActionResult
    }
  }
  interface PluginPanelEvents {
    /** Posted to every open panel after each poll. */
    'fleet.changed': SpyhopFleetView
  }
}
