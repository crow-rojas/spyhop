<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="Spyhop" height="72">
  </picture>
</h1>

Watch over and arrange the machines your coding agents run on.

Spyhop is a small Rust agent you run on each machine (Linux, WSL2, Windows, macOS) plus an
[Orca](https://github.com/stablyai/orca) plugin that shows them all in one place. The agent
reports systemd services and timers, their journal, Docker containers and CPU/memory; restarts
the units you allow; keeps the agents' browser windows on the virtual desktop and monitor you
assign them without stealing focus; and pauses heavy agent work while you play a game. It is
reached over your Tailscale tailnet, so it has no login of its own: any device you own on the
tailnet can read it and use the few actions `fleet.toml` allows (see the spec's security section).

One file, `fleet.toml`, describes every machine.

**Status: early.** `spyhop check` validates `fleet.toml` (see [examples/fleet.toml](examples/fleet.toml)). The
agent on Linux serves systemd units, their journal, Docker containers and metrics, and starts,
stops and restarts the units in `control` through its tailnet URL; on macOS and Windows it serves
metrics only; every agent answers `/api/v1/fleet` for itself and its peers. The MCP tools are
read-only. Read [docs/spec.md](docs/spec.md) for the
design and [docs/plan.md](docs/plan.md) for the build order.

Install: no release yet. Build with `cargo build --release -p spyhop`, then follow
[docs/install-linux.md](docs/install-linux.md), [docs/install-windows.md](docs/install-windows.md)
or [docs/install-macos.md](docs/install-macos.md); the plugin loads from `plugin/` as a development
folder ([plugin/README.md](plugin/README.md)). [docs/release.md](docs/release.md) is the release
checklist.

Spyhop borrows proven approaches from [Beszel](https://github.com/henrygd/beszel),
[VirtualDesktopAccessor](https://github.com/Ciantic/VirtualDesktopAccessor) and others; the spec
credits each one where it is used.

## Code signing policy

Windows releases are to be signed through SignPath Foundation's free program for open-source
projects (not signed yet): free code signing provided by
[SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
The [code signing policy](docs/code-signing-policy.md) says what is signed, who approves each
release, and what Spyhop sends over the network (only to the machines you list).

License: [MIT](LICENSE).
