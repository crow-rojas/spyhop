# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

Windows releases of Spyhop are signed so that `spyhop.exe` passes Smart App Control and
SmartScreen. Signing is set up only after SignPath Foundation accepts the project; until then
releases are unsigned.

## What gets signed

- `spyhop.exe` in `spyhop-x86_64-pc-windows-msvc.zip`, the Windows archive of a GitHub Release of
  [crow-rojas/spyhop](https://github.com/crow-rojas/spyhop/releases).
- Nothing else: not the Linux or macOS binaries, not the installer scripts, not the Orca plugin
  (TypeScript that Orca loads from source), and never a binary built anywhere but the release
  workflow.

Every signed binary is built from this repository's source by the release workflow
(`.github/workflows/release.yml`) on GitHub-hosted runners, from a signed `vX.Y.Z` tag on `main`.
The build scripts and the workflow are part of the source and are reviewed like any other code.
Spyhop contains no proprietary code; its dependencies are open source crates listed in
`Cargo.lock`. Its product name is `Spyhop` and its product version is the release version
(`crates/spyhop/build.rs`).

## Team roles

| Role | Members |
| --- | --- |
| Committers and reviewers | [crow-rojas](https://github.com/crow-rojas) |
| Approvers | [crow-rojas](https://github.com/crow-rojas) |

- **Committers** may change the source on `main` directly.
- **Reviewers**: a committer reviews every change proposed by anyone else (a pull request, a
  patch) before it is merged.
- **Approvers**: an approver approves each signing request by hand in SignPath, after checking
  that it comes from the release workflow for a tag they meant to release.

All team members use multi-factor authentication on GitHub and on SignPath.

## Privacy

This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it.

In detail: a Spyhop agent answers only on `127.0.0.1` and on the tailnet address the operator
publishes with `tailscale serve`, and it contacts only the other machines listed in the
operator's `fleet.toml` (`[machines.<name>].url`). It sends no telemetry, checks for no updates
and contacts no service of the Spyhop project. The Orca plugin talks only to the agent URL set in
its settings. Spyhop relies on [Tailscale](https://tailscale.com), which the operator installs
separately and which has its own [privacy policy](https://tailscale.com/privacy-policy).

## System changes and removal

Spyhop installs nothing by itself: the install guides ([Linux](install-linux.md),
[Windows](install-windows.md)) say each step that starts it at boot or log on, publishes it on the
tailnet, or lets it control units, and how to remove each one ("Remove"). What it may change on a
machine (restarting allowed units, pausing them in game mode, moving windows) is limited to what
`fleet.toml` lists and is described in [the spec](spec.md).

## Reporting a problem

Report a signed binary that misbehaves, or a breach of this policy, in a
[GitHub issue](https://github.com/crow-rojas/spyhop/issues) or to SignPath Foundation
(support@signpath.io).
