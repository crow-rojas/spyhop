# Spyhop Orca plugin

A right-sidebar panel that shows the machines Spyhop agents watch: a tab per machine, its
systemd units and timers (state, last and next run) and the selected unit's last 200 log lines.

- `worker/main.ts`: the plugin's worker. Orca runs it on the desktop machine; it polls
  `GET <Agent URL>/api/v1/fleet` every *Poll interval* seconds and answers the panel's
  `fleet.get`, `fleet.refresh` and `unit.logs` requests. Panels have no network of their own.
- `src/panel.tsx`: the panel (Orca components, no build step). `src/protocol.ts` types both sides.
- Access it asks for: its own settings (`settings:own`). Nothing else yet.

## Install on the Mac (from the repository folder)

Prerequisites: Orca 1.4.247 or newer, and a Spyhop agent published on the tailnet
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

The panel should show a `crowpc-dev` tab with the `mercado-*` timers and services, `orca-serve`,
`docker`, `tailscaled`, `healthcheck-dev` and the `user:ci-node*` units. Click a unit to see its
log. To see it the way Orca draws it, `orca plugin shot local.spyhop` saves a PNG.

If the panel says **Cannot reach the agent**, the message is what the worker got: a timeout
means the Mac cannot reach the tailnet name, `HTTP 403` is the login check, `HTTP 421` the host
check. `orca plugin logs local.spyhop` shows the worker's log.

To update after a `git pull`, Orca reloads the development folder by itself
(`orca plugin dev reload` forces it). To remove it: `orca plugin dev unload ~/path/to/spyhop/plugin`.

## Develop

```sh
orca plugin validate plugin
orca plugin test plugin       # src/*.test.ts(x) in Node with orca/testing
orca plugin check plugin      # renders the panel for each src/panel.check.ts scenario
SPYHOP_LIVE_URL=http://127.0.0.1:7307 orca plugin test plugin   # also against a running agent
orca plugin types plugin      # typings into plugin/.orca/types, for tsc -p plugin
```
