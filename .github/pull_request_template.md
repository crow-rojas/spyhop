## What and why

<!-- What this changes and why. Link the issue if there is one. -->

## Checks

- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
- [ ] If `plugin/` changed: `orca plugin validate plugin`, `orca plugin test plugin` and `orca plugin check plugin` pass
- [ ] If `web/index.html`'s inline style or script changed: the CSP hashes in `crates/spyhop/src/server/page.rs` are updated
- [ ] Docs updated (README, `docs/`, `plugin/README.md`) where behaviour changed
- [ ] Commits follow Conventional Commits and are signed
