# Midnight PDM — Implementation Plan

> **Status (2026-12-16):** Phases 1–2 implemented and verified end-to-end
> (chunking/CAS/manifests, server REST+locks+SSE, daemon watcher/sync/locks/IPC,
> CLI, egui UI, Dolphin KF6 plugin builds). Phase 3 Windows COM shell is a
> scaffold (needs Windows toolchain). See README.md / AGENTS.md.

Source spec: `cad_pdm_architecture_implementation_plan.md`
Name: **Midnight PDM**

## Decisions (confirmed with user)

- **Scope:** Build incrementally, phased. Start with Phase 1, then proceed phase by phase.
- **Server API:** REST over `axum` + binary chunk streams over HTTPS. SSE (or long-poll) for change events.
- **Desktop UI:** `egui`/`eframe` (`pdm-ui`), pure Rust.
- **Platforms:** Cross-platform core first (Linux + Windows); OS-specific shell integrations (Windows COM DLL, KDE Dolphin KF6 plugin) built in later phases behind `cfg` / separate crates.
- **Deployment:** Single `pdm-server` binary, SQLite default, optional PostgreSQL later; local or S3 blob store.

## Workspace layout

```
CAD-PDM/
├── Cargo.toml                  # workspace root
├── crates/
│   ├── pdm-core/               # shared lib: models, chunking, hashing, manifests, ignore rules
│   ├── pdm-server/             # axum REST API, SQLite/Postgres, lock engine, blob store, backup job
│   ├── pdm-daemon/             # local service: watcher, debounce, sync engine, lock enforcer, IPC
│   ├── pdm-cli/                # CLI for init/login/sync/lock/status
│   ├── pdm-ui/                 # egui desktop app
│   ├── pdm-ipc/                # shared IPC message types + client/server helpers (JSON over socket/pipe)
│   └── pdm-shell-win/          # Windows COM shell extension (cdylib) — Phase 3
├── dolphin-plugin/             # KDE Dolphin KF6 plugin (C++/CMake) — Phase 3
├── deploy/
│   ├── server.toml             # server config template
│   ├── client.toml             # client config template
│   └── docker-compose.yml
└── PLAN.md
```

## Phase 1 — Core storage, chunking, local daemon skeleton (weeks 1–2)

**Goal:** `pdm-core` + `pdm-cli` can chunk/hash/compress files, build manifests, and verify dedup on local CAS. `pdm-daemon` skeleton starts, watches a vault dir, writes `state.db`.

- [ ] 1.1 Workspace scaffold: `Cargo.toml` workspace, shared lint config, `tracing` setup, CI-friendly `cargo test`.
- [ ] 1.2 `pdm-core` data models: `RelPath` (normalized `/`-separated), `ChunkRef`, `Manifest` (serde JSON), `LockRecord`, `SyncState`, `Config`; forward-slash normalization + vault-relative validation.
- [ ] 1.3 `pdm-core` ignore engine: default patterns `~$*`, `*.tmp`, `*.swp`, `*.bak`, `.pdm/`, `.git/`, plus user-configurable globs (`ignore` crate or `globset`).
- [ ] 1.4 `pdm-core` chunker: FastCDC wrapper, defaults min=256KiB / avg=1MiB / max=4MiB, streaming API (bounded memory).
- [ ] 1.5 `pdm-core` hasher/compressor: BLAKE3 chunk + whole-file hashes; zstd level 3 compress/decompress with incompressible-data passthrough (`codec: 'zstd' | 'none'`).
- [ ] 1.6 `pdm-core` manifest builder: assemble `Manifest` from chunk results; canonical serialization for `manifest_hash`.
- [ ] 1.7 `pdm-core` local CAS: content-addressed store `blobs/<aa>/<bb>/<hash>.zst` + `manifests/<hash>.json`, atomic writes (tmp+rename), GC of unreferenced chunks.
- [ ] 1.8 Tests: synthetic 100MB–1GB files, insert/delete edits → verify CDC chunk reuse rate, round-trip compress/hash/manifest, CAS integrity.
- [ ] 1.9 `pdm-cli` basics: `init`, `status`, `sync` (local-only dry-run), `lock/unlock` stubs.
- [ ] 1.10 `pdm-daemon` skeleton: config load (`client.toml` under `$XDG_CONFIG_HOME/pdm` / `%APPDATA%\pdm`), SQLite `state.db` with WAL (`local_files`, `pending_actions` per spec §6.2), IPC listener stub.

## Phase 2 — Server, locking & sync engine (weeks 3–4)

- [ ] 2.1 `pdm-server` scaffold: `axum` router, `server.toml`/env config, tracing, graceful shutdown.
- [ ] 2.2 Server DB layer: SQLite (WAL) schema per spec §6.1 (`users`, `vaults`, `files`, `file_versions`, `locks`, `chunks`, `change_log`); `sqlx` or `rusqlite` — pick `sqlx` for Postgres parity later. Token auth (hashed bearer tokens), admin bootstrap command.
- [ ] 2.3 Blob store trait + local backend (`blobs/<aa>/<bb>/<hash>.zst`); S3 backend behind feature flag (defer or stub).
- [ ] 2.4 Lock endpoints: `POST /api/v1/locks/acquire|release|heartbeat`, `GET /api/v1/locks?paths=`, force-unlock (admin, audited), TTL expiry sweeper.
- [ ] 2.5 Chunk endpoints: `POST /api/v1/chunks/missing` (batch hash query → missing list), `PUT /api/v1/chunks/{hash}` (idempotent upload, verify hash), `GET /api/v1/chunks/{hash}` (download, verify).
- [ ] 2.6 Manifest/version endpoints: `POST /api/v1/manifests/commit` (atomic version bump, write manifest, append `change_log`), `GET /api/v1/files/{path}/versions`, `GET /api/v1/changes?since_seq=` + SSE stream.
- [ ] 2.7 `pdm-ipc` crate: length-prefixed JSON messages per spec §6.4 (`GetFileStatuses`, `LockFiles`, `UnlockFiles`, `SyncNow`, `ForceUnlock`, `GetVersionHistory`, `RestoreVersion`); server on Unix socket (`$XDG_RUNTIME_DIR/pdm-daemon.sock`, mode 0600) and Windows named pipe `\\.\pipe\pdm-daemon-<user>` (DACL-restricted).
- [ ] 2.8 `pdm-daemon` watcher: `notify` + per-path debounce (~1000ms, configurable), ignore rules, enqueue `PathChanged`.
- [ ] 2.9 Sync engine: chunk → missing-chunk query → bounded parallel upload (4–8) → manifest commit; download path with per-chunk + whole-file hash verification, atomic tmp+rename writes.
- [ ] 2.10 Lock enforcer: heartbeat loop, read-only enforcement (`chmod a-w` Linux now; `FILE_ATTRIBUTE_READONLY` Windows via `windows-sys` in cfg), lock-conflict detection, `.conflict-<user>-<ts>` copy generation, offline `pending_actions` queue with retry.
- [ ] 2.11 `pdm-cli` wired to daemon IPC; end-to-end test: two daemon instances (two vault dirs) sync against one server, verify lock conflict + offline queue.

## Phase 3 — UI & shell integrations (weeks 5–7)

- [ ] 3.1 `pdm-ui` (egui/eframe): first-run wizard (server URL, token, vault path, ignore patterns, auto-lock exts), lock manager list, per-file sync status, version history + restore, connection status.
- [ ] 3.2 `pdm-ui` talks only to `pdm-daemon` IPC; spawn/attach daemon lifecycle (start if not running).
- [ ] 3.3 Windows `pdm-shell-win` (cdylib): `IExplorerCommand` context menu (`PDM → Lock/Unlock/Sync/History`), all work in `catch_unwind`, 150ms status timeout, forward over named pipe. Deferred until Windows build env available.
- [ ] 3.4 Windows icon overlays: max 2–3 `IShellIconOverlayIdentifier` handlers querying daemon status cache.
- [ ] 3.5 KDE Dolphin plugin (`KAbstractFileItemActionPlugin`, CMake + KF6): context actions via `QLocalSocket` to daemon socket; `.desktop` fallback service menu.
- [ ] 3.6 Read-only attribute re-apply watchers on both OSes; SolidWorks `~$*` ignore verified.

## Phase 4 — Backups, hardening, packaging (weeks 8+)

- [ ] 4.1 Server backup job: WAL checkpoint + copy `manifests/` + `blobs/` (or DB dump) to `backup.destination_dir`, rotation per `retain_snapshots`; restic/kopia optional hook.
- [ ] 4.2 Restore/download-version flows in UI + CLI; vault snapshot export.
- [ ] 4.3 Hardening: lease-expiry tests, offline/reconnect matrix, conflict-copy UX, rate limits on chunk endpoints, token rotation.
- [ ] 4.4 Packaging: `server.toml`/`client.toml` templates, `docker-compose.yml`, systemd user unit for daemon, Windows service/tray notes, release builds (strip, LTO, `panic=abort` for shell DLL only after catch_unwind audit).

## Key risks / notes

- **Windows COM stability:** shell DLL must never panic/network/hash in-process — strict `catch_unwind`, thin forwarding only.
- **Overlay slot scarcity:** ≤3 overlay handlers, cached status, fast timeout.
- **Save flush patterns:** debounce window prevents hashing half-written CAD saves; atomic rename on writes.
- **Linux SolidWorks:** Dolphin clients are sync/lock/review workstations only — no SW plugin coupling anywhere.
- **S3 backend:** stub the trait in Phase 2; implement only if needed.
