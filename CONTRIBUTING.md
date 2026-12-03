# Contributing to Treile

Thanks for helping. Treile is small, so the rules are short. Read [docs/spec.md](docs/spec.md)
for the design before a large change, and open an issue first if you are unsure it fits.

## Build and test

Rust comes from `rust-toolchain.toml` (rustup installs it). Then:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p treile        # target/release/treile
treile check --config examples/fleet.toml --machine crowpc-dev
```

CI runs the same commands on Linux, Windows and macOS, with `-D warnings`.

A few tests touch the real system, so they are opt-in:

- `cargo test -p treile-linux --test game_mode -- --ignored` creates and removes its own transient
  user units (`treile-test-*`). It needs a systemd user manager.
- `TREILE_X11_TEST_DISPLAY=:99 cargo test -p treile-linux --test x11` needs a throwaway X server
  (Xvfb with openbox, as in CI). Never point it at your own display.

The Orca plugin in `plugin/` has no build step. You need the Orca CLI, from Orca 1.4.276 or
newer:

```sh
orca plugin validate plugin
orca plugin test plugin       # src/*.test.ts(x) in Node
orca plugin check plugin      # renders each panel scenario
```

If you edit the inline `<style>` or `<script>` of `web/index.html`, run
`cargo test -p treile phone_page`. Then copy the hashes it prints into
`crates/treile/src/server/page.rs`: the page's Content-Security-Policy pins them.

## Commits and pull requests

- [Conventional Commits](https://www.conventionalcommits.org/): `feat(agent): …`, `fix(plugin): …`,
  `docs: …`, `ci: …`. The scopes in use are `agent`, `cli`, `config`, `core`, `linux`, `windows`,
  `mcp`, `plugin`, `web` and `assets`.
- Small commits that each build and pass the tests.
- Signed commits (`git commit -S`, SSH or GPG): GitHub should show them as **Verified**.
- English in code, comments and docs. Credit any project whose approach you borrow in
  [CREDITS.md](CREDITS.md) and in the spec.
- Open a pull request against `main`. CI must be green, and a maintainer reviews every change
  from outside the team before it is merged
  ([code signing policy](docs/code-signing-policy.md#team-roles)).

Changes to `.github/workflows`, the build scripts or `dist-workspace.toml` change what gets built
and signed, so they get the closest review.

## License

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE),
like the rest of Treile.

## Conduct and security

This project follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately
as described in [SECURITY.md](SECURITY.md), never in a public issue.
