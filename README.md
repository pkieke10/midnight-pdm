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
| `pdm-ui` | `Slint` desktop app: setup wizard, file statuses, lock/unlock, history & restore |
| `pdm-shell-win` | Windows Explorer COM extension (`IExplorerCommand` + overlay) — *scaffold, needs Windows toolchain* |
| `dolphin-plugin/` | KDE Dolphin `KAbstractFileItemActionPlugin` (KF6) — **builds on this machine** |

## Quick start (Linux)

```bash
# 0. Build + install binaries to ~/.local/bin and register the app-menu entry
./install.sh

# 1. Server (dev config keeps data in ./pdm-data)
cargo build --release -p pdm-server
PDM_ADMIN_TOKEN=secret ./target/release/pdm-server --config deploy/server.dev.toml

# 2. Client setup — launch 'Midnight PDM' from your app menu; the wizard
#    signs you in (username+password or API token), lists the server's
#    vaults to pick from (or create a new one), and asks for the local
#    folder. Saving auto-restarts pdm-daemon.
pdm-ui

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
  -d '{"username":"alice","role":"member","password":"alice-password"}'
# returns { "token": "..." } once — the API token for daemon/CLI setup
```

### Web admin UI

Open **`http://<server>:8443/`** in a browser — a built-in admin panel lets you:

- **Sign in** with username + password (or an API token).
- **Vaults**: list every vault on the server (the source of truth), create new
  ones, and copy the vault ID + a ready-made client config snippet.
- **Users** (admin): create users with username/password/role; the API token
  is shown once at creation.
- **Locks**: view active locks per vault and force-unlock (admin).
- **Storage & Backups** (admin): view disk and vault usage, create or verify snapshots, and preview garbage collection.
- **Account**: set or change your password (min 8 chars, argon2-hashed).

Password logins issue 30-day session tokens; daemon/CLI keep using the
per-user API token. Set the bootstrap admin password at first run with
`PDM_ADMIN_PASSWORD`, or any user can set theirs via `POST /api/v1/auth/set_password`.

### Sharing a vault with your team

1. Admin creates the vault (web UI or `POST /api/v1/vaults`) — e.g. `engineering`.
2. Admin creates each member (web UI Users tab, or the curl above) and hands
   them their **API token** (shown once) — or they set a password and use the
   web UI.
3. Each member runs `pdm-cli setup --server https://pdm.internal:8443
   --token <their-token> --username <name> --vault /path/to/local/folder
   --vault-id engineering` (the vault ID is shown in the web UI vault list).
4. `pdm-daemon` syncs that local folder to the shared server-side vault.
   Locks, versions, and conflict handling are identical for everyone.

## How sync works

1. `notify` watcher + ~1s per-path debounce observes the local vault;
   `~$*`, `*.tmp`, `.pdm-tmp*`, `.git/` etc. are ignored.
2. Tracked files stay read-only until this device holds their server lease.
   Saves made while locked remain local and are not published yet.
3. **Unlock & Sync** checks in the saved bytes while the lease is still
   active: stream through FastCDC (256KiB/1MiB/4MiB), hash with BLAKE3,
   compress with zstd when useful, upload missing chunks, and commit one
   immutable file version. A failed check-in retains the lock and local edit.
4. After check-in, the lock is released. Daemons poll
   `/changes?since_seq=` (or SSE `/changes/stream`) and apply remote versions
   atomically with per-chunk and whole-file hash verification. Local conflicts
   are preserved as `name.conflict-<user>-<ts>.<ext>`.
5. Locks are server leases with TTL and heartbeats; administrators can
   force-unlock when configured.

## Backups

Configure `[backup]` in `server.toml` and give the server write access to a dedicated backup location, preferably a separately mounted drive. Incremental snapshots share independently copied chunks and manifests and keep a consistent SQLite database per snapshot. The server CLI supports creation, listing, verification, restoration to a new directory, and garbage collection. Existing full-copy backups remain available.

Read the [storage and backup guide](website/docs/storage-backups.md) for configuration, recovery procedures, legacy backups, and storage metrics. See the [v0.5.0 upgrade notes](website/docs/releases/v0.5.0.md) for the first incremental backup after an upgrade.

## Deploy

- `deploy/server.toml` — server config (SQLite, local blobs, lock TTLs, backup schedule and storage warnings)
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
