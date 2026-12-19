---
title: Architecture
description: How Midnight PDM is put together and how data flows through it
---

## Design goals

Midnight PDM exists because SolidWorks has no usable PDM story for small
teams: it needs **zero plugin** (works through the filesystem, so any CAD
app benefits), **self-hosted** (files never leave your network), and
**efficient** for large assemblies (multi-GB files must not be re-uploaded
on every save).

The core bet: make the filesystem the integration surface. The daemon
watches a normal folder; SolidWorks sees a normal folder. Locking is
enforced by flipping the read-only bit — every application on earth
respects that.

## Workspace map

```
crates/
  pdm-core      Pure library: chunking, hashing, compression, CAS, manifests,
                ignore rules, vault-relative path safety. No I/O beyond files.
  pdm-ipc       Shared wire protocol: Request/Response DTOs + transport
                (unix socket / named pipe, length-prefixed bincode-ish JSON).
  pdm-server    Axum REST API + embedded web UI + SQLite + blob/manifest store
                + scheduled backups.
  pdm-daemon    Per-workstation agent: watcher, commit pipeline, lock
                heartbeats, change-log polling, offline queue, IPC server.
  pdm-cli       Thin IPC client — every command maps to a Request.
  pdm-ui        Slint desktop app (setup wizard, file dashboard, history,
                updater, Windows tray).
  pdm-shell-win Windows Explorer shell extension (experimental scaffold).
dolphin-plugin/ KDE Dolphin context-menu plugin (KIO).
webui/          React + TypeScript + Tailwind SPA, embedded into pdm-server.
deploy/         systemd units, Dockerfile, docker-compose, NSIS installer,
                server.toml, install scripts.
website/        This documentation (Docusaurus).
```

Dependency direction is strictly downward: `pdm-core` ← everything;
`pdm-ipc` ← `pdm-daemon`/`pdm-cli`/`pdm-ui`. The server never depends on
the daemon crates and vice versa — they only share `pdm-core` types.

## The sync pipeline

```
 filesystem                    daemon                        server
 ───────────                   ──────                        ──────
 user saves file
      │
      ▼
 notify watcher ──debounce──▶ on_path_changed(rel, deleted)
                                   │
                    deleted? ──────┼────▶ handle_local_delete
                                   │         POST /files (mark_deleted)
                                   │
                    changed? ──────┼────▶ maybe_commit
                                   │         hash file → same as state?
                                   │         yes → skip
                                   │         no  → commit_file
                                   │              │
                                   │              ▼
                                   │         FastCDC chunk (avg 64KiB,
                                   │         normalized chunking)
                                   │              │
                                   │              ▼
                                   │         BLAKE3 per chunk → zstd
                                   │              │
                                   │              ▼
                                   │         POST /chunks (missing only)
                                   │              │
                                   │              ▼
                                   │         build manifest JSON
                                   │         (path → [(hash,size,offset)])
                                   │              │
                                   │              ▼
                                   │         POST /manifests → new version
                                   │
 remote change ◀──GET /changes?since=seq── poll_changes (every sync_interval)
      │                                        │
      ▼                                        ▼
 apply_change: fetch manifest → stream chunks →
 verify hashes → write file (conflict → .conflict-<user>-<ts>)
```

Key properties:

- **Streaming, not buffering.** Chunks flow disk→compress→upload and
  download→verify→disk; a 4 GB assembly never sits in memory.
- **Dedup is content-addressed.** `blobs/<aa>/<bb>/<blake3>` on the server;
  a chunk already present is never re-uploaded. Manifest JSON lives under
  `manifests/<hash>.json`.
- **Versions are immutable manifests.** `files.latest_version` points at a
  manifest hash; history is a list of manifest hashes — restore is just
  "apply an older manifest as a new commit".
- **The change log is the replication log.** Every mutation appends a row to
  `change_log(vault_id, rel_path, event_type, payload, seq)`. Clients poll
  `GET /changes?since=<last_seq>` — at-least-once, idempotent apply.

## Locks & leases

Locks are **server-side rows with expiry**, not filesystem state:

```
locks(vault_id, rel_path, user_id, device_id, expires_at)
```

- `POST /locks` acquires (409 if held by another live lease).
- The daemon **heartbeats** every lock it holds (~TTL/3); a crashed
  workstation's leases simply expire — nothing wedges.
- On conflict the daemon flips the local file read-only
  (`chmod a-w` / `FILE_ATTRIBUTE_READONLY`); on acquire it chmods +w.
- `allow_admin_force_unlock` lets admins break leases from the web UI.

## Local state (daemon)

`~/.local/share/pdm/daemon/state.db` (SQLite):

- `local_files` — per-file tracking: `rel_path`, `sync_state`
  (`SYNCED`/`LOCAL_MODIFIED`/`SYNCING`/`CONFLICT`/`LOCKED_OTHER`/`ERROR`),
  `latest_version`, `file_hash`, `lock_owner`, `last_error`.
- `pending_actions` — offline queue (lock/unlock/delete) retried by
  `process_pending`.
- `meta` — `last_seq` (change-log cursor), `vault_marker` (resets tracking
  when `vault_path` changes).

`vault_marker` is why switching vaults in Setup wipes `local_files` — old
paths can't leak into the new vault's status.

## IPC

`pdm-ipc` defines the `Request`/`Response` enum (serde, tagged). Transport
is a length-prefixed JSON stream over:

- Linux: `~/.cache`/`/run/user/<uid>/pdm-daemon-<user>.sock` (unix socket)
- Windows: `\\.\pipe\pdm-daemon-<user>` (named pipe)

`pdm-cli`, `pdm-ui`, and the Dolphin plugin are all thin clients — there is
no privileged "admin" channel; authz lives on the server.

## Server internals

- **axum** router under `/api/v1`: `auth`, `users`, `vaults`, `files`,
  `chunks`, `manifests`, `locks`, `changes`, `events` (SSE).
- **SQLite** via `rusqlite` (bundled) — single file, WAL mode. `db.rs` is
  manages application metadata. Backups and inventory use separate read connections.
- **Auth**: bearer tokens (API) or session cookies (web login). Login is
  throttled — 5 failures → 60s lockout per IP+user.
- **Web UI**: `webui/dist` is embedded via `rust-embed`; `/` redirects to
  `/ui`, extensionless paths fall back to `index.html` (SPA routing), SSE
  accepts `?token=` for `EventSource`.
- **Backups**: the server uses SQLite’s online backup API and saves independently copied chunks and manifests in a shared repository. Retained snapshots share immutable objects. See [storage and backups](../storage-backups.md).

## Desktop UI (Slint)

`crates/pdm-ui/src/ui/main.slint` is declarative UI; `main.rs` is the host:

- A 50ms timer polls IPC (`GetDaemonStatus`, `ListFiles`, pending messages)
  and pushes state into Slint properties — the .slint file never does I/O.
- Wizard fields are **two-way synced**: `pull_inputs()` reads UI→state each
  poll, `sync_ui()` writes state→UI. Order matters — pulling first keeps
  programmatic updates (e.g. the session token from `Authed`) from being
  clobbered.
- `actions.rs` maps UI intents to `Request`s; `update.rs` checks GitHub
  releases and downloads assets; `tray.rs` (Windows) uses the HWND captured
  via `WindowAdapter::window_handle_06()`.

## Platform-specific bits

| Concern | Linux | Windows |
|---|---|---|
| IPC | unix socket in `$XDG_RUNTIME_DIR` | named pipe |
| Read-only bit | `chmod a-w` | `FILE_ATTRIBUTE_READONLY` |
| Daemon autostart | systemd user unit | installer logon task / `shell:startup` |
| File manager UI | Dolphin KIO plugin | Explorer shell ext (experimental) |
| Tray | — | `tray-icon` + `windows-sys` |

## Release process

1. Bump `version` in root `Cargo.toml` **and** let `cargo metadata`
   regenerate `Cargo.lock` (workspace members inherit it).
2. Commit, `git tag -a vX.Y.Z`, push commit **and** tag.
3. `.github/workflows/release.yml` verifies tag==version, builds webui +
   all four binaries on `windows-latest` and `ubuntu-latest`, NSIS-installs
   the Windows set, and publishes a GitHub Release with three assets:
   `MidnightPDM-Setup-*.exe`, `midnight-pdm-windows-x64.zip`,
   `midnight-pdm-linux-x64.tar.gz`.

The in-app updater (`pdm-ui` → Check for Updates) reads that same release.
