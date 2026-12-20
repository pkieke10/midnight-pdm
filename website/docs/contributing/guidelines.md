---
title: Code guidelines
description: Conventions for contributing to Midnight PDM
---

## Ground rules

- **Rust 2021, Rust 1.89 or newer.** Run `cargo fmt --all` before committing;
  keep `cargo build --workspace` and `cargo test --workspace` warning-free.
- **No new dependencies without reason.** Prefer what's already in
  `Cargo.toml`; if you must add one, pick a version ≥7 days old and avoid
  floating ranges.
- **Small diffs.** Match the surrounding style; don't reformat unrelated
  code. Comments only where the *why* isn't obvious — the codebase is
  lightly commented by design.

## Crate rules

### `pdm-core` — pure library

- No network, no daemon state, no globals. Everything is a function over
  bytes/paths.
- `RelPath` is the only accepted path type across crate boundaries — it
  rejects absolute paths and `..` at construction. Never pass raw `String`
  paths between crates.
- Chunking/hashing/compression stay streaming: take `impl Read`, return
  iterators/writers — never `Vec<u8>` a whole file.

### `pdm-ipc` — the contract

- `Request`/`Response` are serde-tagged enums. **Adding a variant is a
  wire-protocol change**: old daemons will fail to deserialize unknown
  requests. Add variants at the end, keep fields optional where possible,
  and bump nothing else — the daemon and UI ship together.
- Transport stays length-prefixed; don't change framing without a version
  negotiation plan.

### `pdm-server`

- All SQL lives in `db.rs` — handlers in `api/*.rs` call it and map errors
  with the shared `err()` helper. No SQL in handlers.
- Mutating file endpoints must resolve `vault_id`, check access, and record
  file-visible changes in the `change_log` transaction. Notify SSE listeners
  after committing server-visible changes.
- Auth on every route via the `AuthUser` extractor — never hand-roll token
  checks in handlers.
- New SPA routes need a fallback entry in `api/web.rs` (extensionless →
  `index.html`).

### `pdm-daemon`

- `core.rs` dispatches `Request`s; `core/{commit,locks,sync}.rs` hold the
  pipelines. Keep `handle_request` a thin match — logic goes in the
  modules.
- All filesystem writes go through temp-file + rename; never truncate in
  place (a crash mid-write must not corrupt the vault).
- Every local mutation that affects the server must be **idempotent** —
  `process_pending` retries, `poll_changes` replays, `reconcile_vault`
  re-scans. If a path can run twice, it must be safe twice.
- Bound concurrency: scans/commits use semaphores (32), never unbounded
  `tokio::spawn` per file.
- Log with `tracing` (`info`/`warn`/`error` + structured fields), never
  `println!`.

### `pdm-cli` / `pdm-ui`

- Both are **dumb clients**: no business logic, just IPC calls and
  rendering. If you find yourself computing sync state in the UI, it
  belongs in the daemon.
- `pdm-ui` Slint rules: `.slint` does layout/binding only — no I/O, no
  blocking calls. Rust pushes state in on a timer; callbacks send intents.
  Two-way text fields must be pulled *before* pushed each poll (see
  `sync_ui`/`pull_inputs` ordering in `main.rs`).
- Windows-only code stays behind `#[cfg(windows)]` and must compile on
  Linux CI too — that's how the `frame`/`window_handle` regressions
  happened.

### `webui/` (React + TS + Tailwind)

- Functional components + hooks; server state via the existing fetch/SSE
  helpers in `src/lib` — don't add a state library for one page.
- UI primitives live in `src/components/ui` (shadcn-style, hand-rolled) —
  reuse them before writing new ones.
- `npm run build` must pass; the output is embedded by `pdm-server` via
  `rust-embed`, so a broken webui build breaks the server build.

## Testing

- `cargo test --workspace --locked` must pass — integration tests in
  `crates/pdm-server/tests/api.rs` spin up a real server+db; daemon tests
  cover state/commit paths. Add tests for new endpoints and pipeline
  branches, not for getters.
- Webui: no test runner yet — verify `npm run build` and exercise the page
  manually before committing UI changes.

## Commits & releases

- Commit messages: imperative, why-focused, ~70 char subject. Note user-
  visible behavior changes.
- **Version bumps are manual**: root `Cargo.toml` `workspace.package.version`
  + `cargo metadata` for the lockfile, then tag `vX.Y.Z` on that exact
  commit. CI fails the release if they disagree — this has bitten twice.
- Never commit secrets, real vault data, or `pdm-data/`.

## Docs

User-facing changes (new flags, endpoints, UI flows, file locations)
should update `website/docs/` in the same PR — the site *is* the docs.
