---
title: Architecture
description: Components and data flow in Midnight PDM
---

Midnight PDM uses a local daemon to manage a workstation's vault and a
self-hosted server to coordinate locks and store shared history. The desktop
app and CLI talk to the daemon over local IPC; they do not implement sync
themselves.

```text
desktop app / CLI ── local socket or named pipe ──> daemon ── HTTP(S) ──> server
                                                        │                  │
                                                        └─ local files     └─ SQLite and blobs
```

## Components

| Component | Responsibility |
| --- | --- |
| `pdm-core` | Safe vault-relative paths, ignore rules, FastCDC chunking, BLAKE3 hashing, compression, manifests, and content-addressed storage. |
| `pdm-ipc` | Length-prefixed JSON protocol between local clients and the daemon. |
| `pdm-daemon` | File watching, local state, lock permissions, check-in, remote sync, and retries. |
| `pdm-server` | Authentication, vault access, per-file leases, version history, chunk storage, web UI, and backups. |
| `pdm-cli` | Command-line client for setup, status, files, lock, unlock, sync, history, and restore. |
| `pdm-ui` | Slint desktop client for setup, file status, lock, unlock, and history. |
| `webui` | React and TypeScript administration and file history UI embedded in the server. |

## Lock and check-in flow

1. The daemon acquires a server lease for the requested file and makes that
   tracked local file writable.
2. The user edits and saves the file in the usual application. The watcher
   records the local change but does not publish it.
3. On unlock, the daemon reads a stable file snapshot, chunks and hashes it,
   uploads missing chunks, and asks the server to commit a new version while
   the lease is still active.
4. After a successful check-in, the daemon releases the lease and makes the
   tracked file read-only. Other clients receive the new version through
   change polling or server-sent events.

The server verifies that the same user and device hold the active lease before
accepting a manifest. If check-in fails, the daemon retains the lock and local
file for retry. If a remote update collides with local work, the local copy is
preserved for conflict recovery.

## Storage

Files are split into FastCDC chunks and hashed with BLAKE3. The server stores
each distinct chunk once and keeps immutable manifests for file versions.
SQLite stores accounts, vaults, locks, version metadata, and change events.
Optional incremental backups retain database and object data in a repository
that can be verified and restored to a new directory.

The server does not terminate TLS itself. Use a TLS reverse proxy for
connections outside a trusted private network.
