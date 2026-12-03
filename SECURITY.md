# Security policy

## Reporting a vulnerability

Report it privately through GitHub:
[**Report a vulnerability**](https://github.com/crow-rojas/treile/security/advisories/new) (the
Security tab of this repository). Only the maintainers can read it. Please do not open a public
issue, discussion or pull request for a vulnerability.

Include what you found, how to reproduce it, the Treile version (`treile --version`), the OS,
and whether the agent runs natively or in WSL2. The maintainers will answer in the advisory,
agree on a fix and a disclosure date with you, and credit you unless you prefer otherwise.

## Supported versions

Only the latest release gets security fixes.

## Scope

Treile's security model is in [docs/spec.md §10](docs/spec.md#10-security). These are in scope:

- the agent's listeners: the read-only loopback listener and its `Host` check; the tailnet
  listener and its trust in `Tailscale-User-Login`, the `[auth].allow` list, the `Host` check
  and the same-origin check on actions;
- anything that lets a caller act beyond `fleet.toml`'s `control` lists, or read beyond its
  `watch` lists;
- the phone page (its Content-Security-Policy), the MCP server and the Orca plugin's worker;
- the release artifacts and the build that produces them.

Known and accepted for v1, not vulnerabilities: on Windows and macOS the tailnet listener is a
loopback port, so a local process on that machine can forge the `Tailscale-User-Login` header
(spec Q5). Weaknesses in Tailscale, Orca or the operating system belong to those projects.
