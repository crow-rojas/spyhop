# Spyhop Orca plugin

A right-sidebar panel that shows the machines Spyhop agents watch: a tab per machine, its
systemd units and timers (state, last and next run) and the selected unit's last 200 log lines.

- `worker/main.ts`: the plugin's worker. Orca runs it on the desktop machine; it polls
  `GET <Agent URL>/api/v1/fleet` every *Poll interval* seconds and answers the panel's
  `fleet.get`, `fleet.refresh` and `unit.logs` requests. Panels have no network of their own.
- `src/panel.tsx`: the panel (Orca components, no build step). `src/protocol.ts` types both sides.
- `worker/health.ts`: the status bar traffic light and when to notify (pure rules, tested).
- Access it asks for: its own settings and storage, and desktop notifications
  (`settings:own`, `storage:own`, `notifications:show`), plus one MCP server for agents
  (`http://127.0.0.1:7307/mcp`). Orca 1.4.276 or newer.

## Status bar and notifications

A **Fleet** item in the status bar follows every poll:

- red (`danger`): a watched unit failed, a machine is unreachable, or the agent at Agent URL
  did not answer;
- yellow (`warning`): a timer is more than 5 minutes past its next run, or an agent reported
  partial data (for example its user manager did not answer);
- green (`success`) otherwise; grey before the Agent URL is set.

Its text counts the problems (`Fleet 2`), and its tooltip lists them. Pressing it runs
**Spyhop: refresh fleet**, which polls at once. Each time something turns red you get one desktop
notification for everything that turned red in that poll. The same problem does not notify again
for an hour, even if it clears and comes back. Yellow never notifies.

## Game mode

**Spyhop: toggle game mode** turns game mode on or off by hand on the machine that decides
(`[game_mode].detect_on`, crowpc in the example), through its serve URL; the choice holds until
**Spyhop: game mode automatic** hands it back to detection. Both say what happened, or why
nothing did (the deciding machine is unreachable). While game mode is on the **Fleet** item is
yellow and names who paused what; it never notifies, since the pause is on purpose.

## Install on the Mac (from the repository folder)

Prerequisites: Orca 1.4.276 or newer, and a Spyhop agent published on the tailnet
(`docs/install-linux.md`, steps 1 to 3, on crowpc-dev). Check it from the Mac first:

```sh
curl -s https://crowpc-dev.<tailnet>.ts.net/api/v1/health
```

That should print JSON with `"machine":"crowpc-dev"`. A 403 means your login is not in
`[auth].allow`; a 421 means `[machines.crowpc-dev].url` is not that host name.

1. Get the code: `git clone https://github.com/crow-rojas/spyhop.git` (or `git pull` in an
   existing clone).
2. Load the folder `spyhop/plugin` in Orca, either way:
   - In Orca: Settings → Plugins → **Turn on plugins** (once) → **Development folders…** → add
     `…/spyhop/plugin`, then review and enable it. It shows as `local.spyhop`.
   - Or from a terminal: `orca plugin dev load ~/path/to/spyhop/plugin`. It stops with
     `approval_required` and prints the command to run again with `--approve <fingerprint>`; run
     that command after reading what it grants (its own settings, a worker running as you).
3. Settings → Plugins → Spyhop: set **Agent URL** to `https://crowpc-dev.<tailnet>.ts.net`
   (the agent's serve URL, no path). **Poll interval** defaults to 15 s.
4. Open the **Spyhop** panel in the right sidebar (`orca plugin open local.spyhop` from a
   terminal works too).

The **Fleet** item should turn green (or red, listing the peers that are not installed yet,
such as `crowpc` and `mac` from the example `peers`). The panel should show a `crowpc-dev` tab with the `mercado-*` timers and services, `orca-serve`,
`docker`, `tailscaled`, `healthcheck-dev` and the `user:ci-node*` units. Click a unit to see its
log. A unit in `control` shows a **Restart** button under the table; it goes to that machine's
serve URL and says whether the restart finished. To see it the way Orca draws it, `orca plugin shot local.spyhop` saves a PNG.

Task 6's exit check, which changes crowpc-dev, so only with the CTO's go-ahead: stop a watched
unit that is safe to stop for a minute (`sudo systemctl stop mercado-dashboard.service` on
crowpc-dev, then `start` again). Within one poll the item turns red, and exactly one notification
names the unit. After `start` it goes back to green with no new notification.

If the panel says **Cannot reach the agent**, the message is what the worker got: a timeout
means the Mac cannot reach the tailnet name, `HTTP 403` is the login check, `HTTP 421` the host
check. `orca plugin logs local.spyhop` shows the worker's log.

To update after a `git pull`, Orca reloads the development folder by itself
(`orca plugin dev reload` forces it). To remove it: `orca plugin dev unload ~/path/to/spyhop/plugin`.

## MCP server for agents

The plugin also offers the agents Orca launches an MCP server, `spyhop`, at
`http://127.0.0.1:7307/mcp`: the Spyhop agent on the agent's own machine, read-only. It has three
tools:

- `fleet_status`: which machines answer, failed units, CPU/memory, troubled containers, and game
  mode (on or off, automatic or by hand, which machine decides, what is paused where; read from
  the paused peers when the deciding machine does not answer);
- `unit_status`: units filtered by machine, a glob such as `mercado-*.timer`, or `failed_only`, with
  last and next timer runs in UTC, and `paused_by_game_mode` (`timer stopped`, `frozen`) on units
  game mode paused on purpose;
- `unit_logs`: the newest journal lines of one watched unit (at most 500).

Window rules come later and show as `null` (unknown) until then. `game_mode` is `null` when no
reachable machine takes part in game mode.

Exit check, once the agent runs on crowpc-dev and the plugin is enabled (with `--approve`, since
adding an MCP server is new access): in Orca, start a Claude Code agent in a crowpc-dev workspace
and ask "is game mode on and which mercado timers failed today?". It should call `fleet_status`
and `unit_status`, say whether game mode is on, and list failed `mercado-*` timers (or
none).

Whether Orca offers a plugin's MCP server to agents that run on a remote Orca server (crowpc-dev
runs `orca-serve`) is an open question (spec Q4). If the agent does not see the `spyhop` tools,
add the server by hand on that host, either way:

- Orca → Settings → MCP servers → add `spyhop` with URL `http://127.0.0.1:7307/mcp`; or
- for Claude Code there: `claude mcp add --transport http spyhop http://127.0.0.1:7307/mcp`, or the
  stdio form `claude mcp add spyhop -- spyhop mcp` (needs `spyhop` on `PATH`; it reads the local
  agent).

## Develop

```sh
orca plugin validate plugin
orca plugin test plugin       # src/*.test.ts(x) in Node with orca/testing
orca plugin check plugin      # renders the panel for each src/panel.check.ts scenario
SPYHOP_LIVE_URL=http://127.0.0.1:7307 orca plugin test plugin   # also against a running agent
orca plugin types plugin      # typings into plugin/.orca/types, for tsc -p plugin
```
