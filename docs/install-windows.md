# Installing the agent on Windows

Status: plan task 7, code only. **Nothing here has been run on crowpc yet**: the first install is
the CTO's, at the PC, because the agent moves windows and runs scheduled tasks there.

The Windows agent serves the scheduled tasks in `[machines.<name>.tasks]`, window rules from
`[machines.<name>.windows]`, game detection (when this machine is `game_mode.detect_on`), and
metrics. It must run **in the owner's interactive session**: a Windows service lives in session
0, which sees no desktop and no windows (spec §7).

## The one way Treile starts things on Windows: the owner's session, no window

Windows only shows real displays and windows to processes in the owner's interactive session.
A service, an SSH login, or a scheduled task set to "Run whether user is logged on or not" runs in
session 0 (or on a hidden window station) and sees one fake 1024x768 display and no real windows
(seen on crowpc over SSH). So everything Treile starts on Windows starts the same way:

- a **scheduled task** of the owner,
- with an **Interactive logon** (`New-ScheduledTaskPrincipal -LogonType Interactive`, "Run only
  when user is logged on"), so it runs inside their desktop session,
- running **`conhost.exe --headless <program>`**, so a console program opens no window.

The logon task in step 3 is this pattern, and it is the only thing Treile registers: it runs the
fixed command `treile agent`. Treile has no endpoint that runs commands, in a session or anywhere
else (spec §10, no exec); this pattern is how a person starts the agent, not something the agent
offers.

Verified 2026-12-02 on crowpc: a one-shot probe started through this pattern (Interactive task,
`conhost --headless`) read the real displays, DISPLAY1 2560x1440 primary at 0,0 and DISPLAY2
1920x1080 at 2560,0, where the same probe over SSH saw only the fake 1024x768.

`treile displays` and the agent check where they run: outside the owner's session they say so
(and the agent reports window rules degraded) instead of working with the fake display.

## 1. Binary and config

```powershell
# from a release (plan task 12), or: cargo build --release -p treile
New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Programs\Treile" | Out-Null
Copy-Item .\treile.exe "$env:LOCALAPPDATA\Programs\Treile\treile.exe"
New-Item -ItemType Directory -Force "$env:ProgramData\Treile" | Out-Null
Copy-Item .\fleet.toml "$env:ProgramData\Treile\fleet.toml"
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" check
```

`check` picks the machine whose `os = "windows"` and `hostname` (default: the section name)
match this computer's name; on crowpc that is `[machines.crowpc]`.

## 2. Try it in the foreground first

```powershell
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" displays         # monitor numbers for rules
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" desktops-probe   # winvd on this build?
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" windows          # dry run: windows, monitor, rule
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" agent
```

`treile displays` lists the displays as Windows numbers them (Settings > Display), with primary,
bounds, work area and scale: `monitor = N` in a rule is that number. `treile windows` moves nothing: it lists the windows the rules see, the monitor each is on (as
the agent numbers them) and the rule each matches. Check it before the first `treile agent`, which
applies the rules at once.

`desktops-probe` prints the build and desktop count when winvd works on this Windows build, or an
error (or nothing, if winvd crashes it). The agent runs that probe in a child process at start,
and without it does no desktop moves: `/api/v1/health` then shows
`virtual_desktops: degraded` with the build number, and monitor placement still works (spec §15
risk 1). Record what it says on crowpc (build 26300).

Then, from the same PC:

```powershell
curl.exe -s -H "Host: 127.0.0.1:7307" http://127.0.0.1:7307/api/v1/health
curl.exe -s -H "Host: 127.0.0.1:7307" http://127.0.0.1:7307/api/v1/windows
```

`/api/v1/windows` lists the windows the rules see, with the rule each matches; check that
"Agents" and "Extraction" Chrome windows match before letting the agent move them.

## 3. Start at log on

A scheduled task for the owner, at their log on, in their session, with no console window (the
pattern above; `conhost --headless` verified on crowpc, build 26300).

```powershell
$exe = "$env:LOCALAPPDATA\Programs\Treile\treile.exe"
$action = New-ScheduledTaskAction -Execute "conhost.exe" -Argument "--headless `"$exe`" agent"
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
$principal = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName "Treile agent" -Action $action -Trigger $trigger -Settings $settings `
  -Principal $principal -Description "Treile agent (github.com/crow-rojas/treile)"
Start-ScheduledTask -TaskName "Treile agent"
```

`-RunLevel Limited` is enough for windows and for running or ending the owner's own tasks; a task
another account owns answers `403` (access denied).

## 4. Publish on the tailnet

On Windows the tailnet listener is `127.0.0.1:<port+1>` (Tailscale serves no Unix sockets
there), where port is `[machines.<name>].port` or else `[auth].port`. On a PC whose WSL distro
also runs an agent, give the Windows machine its own `port` (e.g. 7317, serve 7318): WSL forwards
its `localhost` ports to Windows. With the default port:

```powershell
tailscale serve --bg 7308
tailscale serve status
```

Any local process could reach `127.0.0.1:7308` and write its own `Tailscale-User-Login` header;
that is the accepted v1 risk of spec §10 and Q5.

## Upgrade

`conhost --headless` starts the agent and exits at once, so the "Treile agent" task shows Ready
while `treile.exe` runs on its own, and stopping the task does not stop it (measured on crowpc,
2026-12-04). End the process itself before replacing the binary, or the copy fails because the
file is in use:

```powershell
Stop-ScheduledTask -TaskName "Treile agent"
Get-Process treile -ErrorAction SilentlyContinue | Stop-Process -Force
Copy-Item .\treile.exe "$env:LOCALAPPDATA\Programs\Treile\treile.exe" -Force
Start-ScheduledTask -TaskName "Treile agent"
& "$env:LOCALAPPDATA\Programs\Treile\treile.exe" --version
```

## Moving from Spyhop (before 0.2.0)

Install `treile.exe` and register "Treile agent" as in steps 1 and 3, after moving the config and
removing the old task. `tailscale serve` points at a port, so it needs no change.

```powershell
Unregister-ScheduledTask -TaskName "Spyhop agent" -Confirm:$false
Get-Process spyhop -ErrorAction SilentlyContinue | Stop-Process
New-Item -ItemType Directory -Force "$env:ProgramData\Treile" | Out-Null
Move-Item "$env:ProgramData\Spyhop\fleet.toml" "$env:ProgramData\Treile\fleet.toml"
Remove-Item -Recurse "$env:ProgramData\Spyhop", "$env:LOCALAPPDATA\Programs\Spyhop"
```

## Remove

```powershell
Unregister-ScheduledTask -TaskName "Treile agent" -Confirm:$false
tailscale serve reset   # removes every serve config of this node: check `tailscale serve status` first
Remove-Item -Recurse "$env:LOCALAPPDATA\Programs\Treile"
```
