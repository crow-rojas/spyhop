# Installing the agent on Linux (and WSL2)

Status: plan task 5. The agent reports units, timers, their journal, Docker containers, metrics
and the fleet view of its peers, and starts, stops and restarts the units in `control`.

Every step below changes the machine, so it runs only with the owner's approval. Nothing here
opens a port: the agent listens on `127.0.0.1:<port>` (read-only) and on a root-only Unix
socket that `tailscale serve` publishes on the tailnet with HTTPS and the caller's identity
(spec §10).

## 1. Binary and config

From a release (once one exists, see `docs/release.md`), download the archive for this machine
from the GitHub Release (`spyhop-x86_64-unknown-linux-gnu.tar.xz`, or `aarch64`), check it
against its `.sha256`, and install the binary system-wide for the service:

```sh
tar -xJf spyhop-x86_64-unknown-linux-gnu.tar.xz
sudo install -m 0755 spyhop-x86_64-unknown-linux-gnu/spyhop /usr/local/bin/spyhop
```

(`spyhop-installer.sh` from the release puts it in `~/.local/bin` instead, which suits running it
by hand, not a root service.) Or build it:

```sh
cargo build --release -p spyhop
sudo install -m 0755 target/release/spyhop /usr/local/bin/spyhop
sudo install -d -m 0755 /etc/spyhop
sudo install -m 0644 fleet.toml /etc/spyhop/fleet.toml   # your file; see examples/fleet.toml
spyhop check --config /etc/spyhop/fleet.toml             # prints the section this host picks
```

`[machines.<name>].url` must be this machine's serve URL (`https://<host>.<tailnet>.ts.net`):
the tailnet listener refuses any other `Host`. `[auth].allow` lists the Tailscale logins
(`tailscale status --json | jq .User`) that may call it. For `user:` units, set
`[machines.<name>.systemd].user`; that user needs a running manager (`loginctl enable-linger <user>`
if it should run without a login).

Game mode (spec §9) records what it pauses in `game-mode.json` in the state directory
(`/var/lib/spyhop` from the unit's `StateDirectory=spyhop`, or `$STATE_DIRECTORY`) before pausing,
and restores exactly that on `off`, after a 5-minute lease without word from the deciding machine,
or on the next start after a crash. It refuses to pause when that file cannot be written.

`[machines.<name>].peers` are the machines `/api/v1/fleet` asks, each at its `url`, through
`tailscale serve` on that machine: each peer's `[auth].allow` must list the login that owns this
device (the same file everywhere does that). `[machines.<name>.docker].socket` lists containers
read-only; root reads it, a normal user needs the `docker` group.

Window rules (`[machines.<name>.windows]`, X11 or KWin) need `[systemd].user` set to the desktop
user. The agent reads that user's session from the user manager's environment:
`systemctl --user show-environment` (as that user) should list `DISPLAY` (and `XAUTHORITY`) while
they are logged in. Most desktops import it; if not, add
`dbus-update-activation-environment --systemd DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP` to the
session's autostart. `/api/v1/health` shows `window_rules` with the reason when it cannot work.

## 2. systemd unit

```sh
sudo install -m 0644 packaging/linux/spyhop.service /etc/systemd/system/spyhop.service
sudo systemctl daemon-reload
sudo systemctl enable --now spyhop.service
journalctl -u spyhop.service -n 20
```

The unit runs the agent as root with `RuntimeDirectory=spyhop`, so the socket is
`/run/spyhop/tailnet.sock`, mode 0600. It needs `journalctl`, `systemd-stdio-bridge` and
`setpriv` (util-linux) on `PATH`; Ubuntu 24.04 has all three.

## 3. Publish on the tailnet

```sh
sudo tailscale serve --bg unix:/run/spyhop/tailnet.sock
tailscale serve status
```

(`tailscale serve --help`, 1.104: Unix sockets are supported on Linux, macOS and BSD.) Serve
adds `Tailscale-User-Login` for requests from untagged devices and strips any copy a caller sends.

## 4. Check it

From another device of an allowed login:

```sh
curl -s https://<host>.<tailnet>.ts.net/api/v1/health
curl -s https://<host>.<tailnet>.ts.net/api/v1/machine
curl -s "https://<host>.<tailnet>.ts.net/api/v1/units/<unit>.service/logs?lines=20"
curl -s "https://<host>.<tailnet>.ts.net/api/v1/units/user:<unit>.service/logs?lines=20"
```

On the machine itself:

```sh
curl -s -H 'Host: 127.0.0.1:7307' http://127.0.0.1:7307/api/v1/health        # 200
curl -s -o /dev/null -w '%{http_code}\n' -H 'Host: evil.example' http://127.0.0.1:7307/api/v1/health   # 421
curl -s -o /dev/null -w '%{http_code}\n' -X POST -H 'Host: 127.0.0.1:7307' \
  http://127.0.0.1:7307/api/v1/units/x.service/restart                           # 404: no mutation here
curl --unix-socket /run/spyhop/tailnet.sock http://x/api/v1/health              # as a normal user: permission denied
```

Units in both `watch` and `control` can be started, stopped and restarted through the serve URL
only; every call is logged with the caller's login (`journalctl -u spyhop.service`):

```sh
curl -s -X POST https://<host>.<tailnet>.ts.net/api/v1/units/<unit>.service/restart   # {"result":"done",...}
curl -s -X POST https://<host>.<tailnet>.ts.net/api/v1/units/<watched-only>.service/restart   # 403
```

`/api/v1/health` reports `systemd`, `systemd_user`, `journal` and `docker` as `ok`, `degraded`
or `off` with the reason. `/api/v1/fleet` lists this machine first, then each peer with
`reachable`, `latency_ms` and, when unreachable, `error`.

## Remove

```sh
sudo tailscale serve reset   # removes every serve config of this node: check `tailscale serve status` first
sudo systemctl disable --now spyhop.service
sudo rm /etc/systemd/system/spyhop.service /usr/local/bin/spyhop
```
