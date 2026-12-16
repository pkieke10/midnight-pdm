# Midnight PDM

Self-hosted **PDM (Product Data Management)** system for CAD files
(SolidWorks `.sldprt`/`.sldasm`/`.slddrw`, `.step`, drawings, exports) and
general project files — with **file locking (check-out/check-in)**,
**content-defined delta sync**, **version history**, and **scheduled backups**.

No SolidWorks plugin coupling: everything works through the filesystem,
file-manager extensions, and a local background daemon.

## Architecture

```
Explorer/Dolphin/pdm-ui ──IPC──> pdm-daemon ──HTTPS──> pdm-server
   (context menus)      (local socket/pipe)   (REST + chunks + locks)
```

| Crate | Purpose |
|---|---|
| `pdm-core` | Vault paths, ignore rules, FastCDC chunking, BLAKE3, zstd, manifests, local CAS |
| `pdm-ipc` | Length-prefixed JSON protocol over unix socket / Windows named pipe |
| `pdm-server` | `axum` REST API: auth, lock leases, chunk/manifest endpoints, change log + SSE, SQLite, blob store, backup job |
| `pdm-daemon` | Local service: fs watcher + debounce, sync engine, lock enforcer (read-only attrs), offline queue, IPC server |
| `pdm-cli` | `pdm` command line: setup/status/files/lock/unlock/sync/history/restore |
| `pdm-ui` | `egui` desktop app: setup wizard, file statuses, lock/unlock, history & restore |
| `pdm-shell-win` | Windows Explorer COM extension (`IExplorerCommand` + overlay) — *scaffold, needs Windows toolchain* |
| `dolphin-plugin/` | KDE Dolphin `KAbstractFileItemActionPlugin` (KF6) — **builds on this machine** |

## Quick start (Linux)

```bash
# 0. Build + install binaries to ~/.local/bin and register the app-menu entry
./install.sh

# 1. Server (dev config keeps data in ./pdm-data)
cargo build --release -p pdm-server
PDM_ADMIN_TOKEN=secret ./target/release/pdm-server --config deploy/server.dev.toml

# 2. Client setup — or just launch 'Midnight PDM' from your app menu;
#    the setup wizard runs automatically on first launch.
pdm-cli setup --server http://127.0.0.1:8443 --token <user-token> \
    --username <name> --vault /path/to/vault --auto-lock-exts .sldprt,.sldasm

# 3. Run daemon (or install deploy/pdm-daemon.service as a systemd user unit)
pdm-daemon &

# 4. Use it
pdm-cli status && pdm-cli files
pdm-cli lock Parts/Bracket.sldprt
pdm-cli unlock Parts/Bracket.sldprt   # commits changes first
pdm-ui                                 # GUI
```

Create extra users (admin token required):

```bash
curl -X POST http://127.0.0.1:8443/api/v1/admin/users \
  -H "Authorization: Bearer <admin-token>" -H 'content-type: application/json' \
  -d '{"username":"alice","role":"member"}'   # returns the user token once
```

## How sync works

1. `notify` watcher + ~1s per-path debounce; `~$*`, `*.tmp`, `.pdm-tmp*`,
   `.git/` etc. are ignored.
2. File is streamed through **FastCDC** (256KiB/1MiB/4MiB) → BLAKE3 per chunk
   → zstd (passthrough when incompressible).
3. `POST /chunks/missing` → upload only absent chunks →
   `POST /manifests/commit` creates an immutable version.
4. Daemons poll `/changes?since_seq=` (or SSE `/changes/stream`) and apply
   remote versions atomically (tmp+rename, per-chunk + whole-file hash
   verification). Local edits that conflict are preserved as
   `name.conflict-<user>-<ts>.<ext>`.
5. Locks are server leases (TTL + heartbeats + admin force-unlock); the
   daemon enforces read-only (`chmod a-w` / `FILE_ATTRIBUTE_READONLY`).

## Deploy

- `deploy/server.toml` — server config (SQLite default, local/S3 blobs, lock TTLs, backup schedule)
- `deploy/client.toml` — client config template
- `deploy/docker-compose.yml` + `deploy/Dockerfile.server`
- `deploy/pdm-daemon.service` — systemd **user** unit

## Dolphin plugin

```bash
cd dolphin-plugin && cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON
cmake --build build
sudo cmake --install build   # installs to kf6/kfileitemaction
```

Right-click files inside the configured vault → *PDM: Lock / Unlock & Sync /
Sync Now / Open in Midnight PDM*.
