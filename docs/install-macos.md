# Installing the agent on macOS

The macOS agent serves metrics and the fleet view (spec §11: no window placement on macOS). It
runs as a per-user LaunchAgent, with no sudo. Like on Windows, its tailnet listener is a loopback
port that the Tailscale app's `tailscale serve` proxies over TCP: `127.0.0.1:<port + 1>`, where
port is `[machines.<name>].port` or else `[auth].port` (7307, so 7308).

Paths:

| What | Where |
| --- | --- |
| binary | `~/.local/bin/treile` (where the release installer puts it) |
| config | `~/Library/Application Support/Treile/fleet.toml` |
| LaunchAgent | `~/Library/LaunchAgents/io.github.crow-rojas.treile.plist` (from `packaging/macos/`) |
| log | `~/Library/Logs/Treile/agent.log` |

## 1. Binary

From a GitHub release, with the shell installer (no sudo; it puts `treile` in `~/.local/bin`):

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/crow-rojas/treile/releases/latest/download/treile-installer.sh | sh
~/.local/bin/treile --version
```

Or the archive by hand (`aarch64` for Apple silicon, `x86_64` for Intel):

```sh
cd "$(mktemp -d)"
curl --proto '=https' --tlsv1.2 -LsSfO https://github.com/crow-rojas/treile/releases/latest/download/treile-aarch64-apple-darwin.tar.xz
tar -xJf treile-aarch64-apple-darwin.tar.xz
mkdir -p ~/.local/bin
install -m 0755 treile-aarch64-apple-darwin/treile ~/.local/bin/treile
```

**Gatekeeper.** The binary is not signed or notarized. `curl` and `tar` do not set the
`com.apple.quarantine` attribute, so either path above runs as is. A file downloaded with a
browser does carry it, and macOS then refuses to run it ("cannot be opened because the developer
cannot be verified"). Clear the attribute once:

```sh
xattr -dr com.apple.quarantine ~/.local/bin/treile
```

## 2. Config

```sh
mkdir -p ~/Library/"Application Support"/Treile
cp fleet.toml ~/Library/"Application Support"/Treile/fleet.toml     # the same file as on every machine
chmod 600 ~/Library/"Application Support"/Treile/fleet.toml
~/.local/bin/treile check --config ~/Library/"Application Support"/Treile/fleet.toml
```

`check` must pick this Mac's section by host name (the machine with `os = "macos"` whose
`hostname`, default the section name, matches the first label of the Mac's host name,
case-insensitively). macOS often reports its host name as an IP address (`192.168.1.104`) when no
`HostName` is set, so from v0.1.1 the agent also tries the Bonjour name,
`scutil --get LocalHostName` (`Cristobals-MacBook-Pro-1`, which the Tailscale node name comes
from). With v0.1.0, or if it still picks none, add `--machine <name>` to the commands and
to `ProgramArguments` in the LaunchAgent (two more `<string>` lines after `agent`), or set
`hostname` in the section to what `scutil --get LocalHostName` prints. From v0.1.1 on this path is the default, so `--config` can
be left out of the commands you type.

## 3. Try it in the foreground

```sh
~/.local/bin/treile agent --config ~/Library/"Application Support"/Treile/fleet.toml
```

In another terminal:

```sh
curl -s -H 'Host: 127.0.0.1:7307' http://127.0.0.1:7307/api/v1/health; echo
curl -s -H 'Host: 127.0.0.1:7307' http://127.0.0.1:7307/api/v1/machine | head -c 300; echo
```

Stop it with Ctrl+C.

## 4. LaunchAgent

```sh
mkdir -p ~/Library/LaunchAgents ~/Library/Logs/Treile
curl -fsSL https://raw.githubusercontent.com/crow-rojas/treile/main/packaging/macos/io.github.crow-rojas.treile.plist \
  | sed "s|__HOME__|$HOME|g" > ~/Library/LaunchAgents/io.github.crow-rojas.treile.plist
plutil -lint ~/Library/LaunchAgents/io.github.crow-rojas.treile.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/io.github.crow-rojas.treile.plist
launchctl print gui/$(id -u)/io.github.crow-rojas.treile | grep -E 'state|pid|last exit'
tail -n 5 ~/Library/Logs/Treile/agent.log      # "treile agent listening ... tailnet=127.0.0.1:7308"
```

`RunAtLoad` starts it at log in, `KeepAlive` restarts it if it exits (at most every 30 s). After
replacing the binary or the config: `launchctl kickstart -k gui/$(id -u)/io.github.crow-rojas.treile`.

## 5. Publish on the tailnet

```sh
tailscale serve status        # note anything already served before adding this
tailscale serve --bg 7308
tailscale serve status
```

With the App Store or standalone Tailscale app, `tailscale` is the app's CLI: if it is not on the
`PATH`, use `/Applications/Tailscale.app/Contents/MacOS/Tailscale` in its place.

Serve passes the caller's name in `X-Forwarded-Host` and keeps `Host` for a TCP backend; the agent
checks it (spec §5). From another machine of the tailnet:

```sh
curl -s https://<mac>.<tailnet>.ts.net/api/v1/health
```

The fleet view of any other agent then lists the Mac as reachable, and the plugin's Fleet light no
longer shows "mac unreachable".

## Moving from Spyhop (before 0.2.0)

Install `treile` and the new LaunchAgent as in steps 1 and 4, after moving the config and
removing the old agent. `tailscale serve` points at a port, so it needs no change.

```sh
launchctl bootout gui/$(id -u)/io.github.crow-rojas.spyhop
rm ~/Library/LaunchAgents/io.github.crow-rojas.spyhop.plist ~/.local/bin/spyhop
mv ~/Library/"Application Support"/Spyhop ~/Library/"Application Support"/Treile
mv ~/Library/Logs/Spyhop ~/Library/Logs/Treile
```

## Remove

```sh
launchctl bootout gui/$(id -u)/io.github.crow-rojas.treile
rm ~/Library/LaunchAgents/io.github.crow-rojas.treile.plist
tailscale serve status        # if Treile's 7308 is the only entry: tailscale serve reset
rm -r ~/Library/"Application Support"/Treile ~/Library/Logs/Treile
rm ~/.local/bin/treile
```
