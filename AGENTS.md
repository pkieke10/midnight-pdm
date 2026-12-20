# Repository instructions

Read [CONTRIBUTING.md](CONTRIBUTING.md) before making changes. Keep the
lock → edit → unlock/check-in workflow intact across daemon and server code.

## Build and test

```bash
cd webui && npm ci && npm run build
cd ..
cargo fmt --all -- --check
cargo build --workspace --locked
test_runtime=$(mktemp -d /tmp/pdm-tests.XXXXXX)
XDG_RUNTIME_DIR="$test_runtime" cargo test --workspace --locked
```

Build `webui/` before `pdm-server`; the server embeds its output. On Linux,
install the Slint development packages listed in `CONTRIBUTING.md`.

`crates/pdm-shell-win` is excluded from the workspace and is experimental.
Keep Windows-specific code behind the appropriate `cfg` and verify the
workspace build on Linux and Windows.

## Data and generated files

- Never commit real vault files, tokens, server databases, backups, or local
  daemon state.
- Keep `local_files` writes as upserts. Files first seen through a check-in
  may not have an existing watcher row.
- Daemon atomic-write siblings use `.pdm-tmp` names and must remain ignored by
  the watcher.
- Update `website/docs/` for user-visible behavior and deployment changes.
