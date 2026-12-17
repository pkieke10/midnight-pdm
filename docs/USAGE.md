# Using Midnight PDM

## Daily workflow

1. Browse to your vault folder in Explorer/Dolphin as usual and edit files.
   The daemon detects saves (after a ~1s debounce), chunks + hashes them,
   uploads only missing chunks, and commits a new version automatically.
2. Right-click a file → **PDM → Lock File(s)** to check it out (others see it
   read-only). **Unlock & Sync** checks it back in.
3. Or use `pdm-ui` for a dashboard of every file's state, or `pdm-cli`.

You never need SolidWorks plugins — everything works through the filesystem.

## File states (what the icons mean)

| State | Meaning |
|---|---|
| `SYNCED` (✓) | Local file matches the latest server version |
| `LOCAL_MODIFIED` (●) | Local edits not yet committed (will auto-sync shortly, or queue offline) |
| `SYNCING` (↻) | Upload/download in progress |
| `CONFLICT` (⚠) | Remote change collided with local edits — your copy was preserved as `name.conflict-<user>-<ts>.<ext>` |
| `LOCKED_OTHER` (🔒) | Someone else holds the lock; local file is read-only |
| `ERROR` (✗) | Last sync attempt failed; see `last_error` |

## Locking semantics

- Locks are **server-side leases** with TTL (default 2h) refreshed by daemon
  heartbeats while the daemon runs.
- If a workstation crashes, the lease expires automatically — files are never
  permanently wedged.
- Locking a file makes the **local copy writable**; a conflicting lock makes
  it **read-only** (`chmod a-w` on Linux, `FILE_ATTRIBUTE_READONLY` on
  Windows).
- `auto_lock_extensions` in `client.toml` can auto-check-out files when you
  edit them (e.g. `.sldprt`, `.sldasm`).

## CLI reference

```bash
pdm-cli status                     # daemon + connection status
pdm-cli files                      # all tracked files & states
pdm-cli lock <path> [<path>...]    # check out (paths are vault-relative)
pdm-cli unlock <path> [...]        # check in; commits dirty files first
pdm-cli unlock --no-commit <path>  # release lock without committing
pdm-cli force-unlock <path>        # admin: break someone else's lock
pdm-cli sync [paths...]            # force sync now (default: all dirty files)
pdm-cli history <path>             # version list
pdm-cli restore <path> <version>   # write an old version back into the vault
pdm-cli socket                     # print the local IPC socket path
```

Paths are **vault-relative** with forward slashes, e.g.
`Assemblies/Chassis/UpperArm.sldasm`.

## GUI (`pdm-ui`)

- Top bar: daemon/connection status, vault path, pending offline actions.
- Table: every tracked file with state icon, version, lock owner.
- Select a file → **Lock / Unlock / History** buttons; history popup offers
  per-version **Restore**.
- **Setup** button re-opens the configuration wizard.
- **Check for Updates** queries the server (`GET /api/v1/update/latest`,
  proxied from GitHub Releases, ~5 min cache) and offers a one-click
  download + install. The updater downloads the platform package, swaps
  the binaries next to the running exe once the app exits, restarts
  `pdm-daemon`, and relaunches `pdm-ui`. The GitHub repo is configured
  server-side via `PDM_UPDATE_REPO` (default `pkieke10/midnight-pdm`;
  empty disables the endpoint).

## Dolphin plugin (KDE)

Right-click a file/folder inside the vault → **Midnight PDM** submenu:

- **Lock** / **Unlock** — acquire or release a checkout lock
- **Sync Now** — flush pending commits and pull remote changes
- **Show in Midnight PDM** — opens the file's status/history in `pdm-ui`

The plugin queries the daemon over the same IPC socket as `pdm-cli` with a
short timeout and degrades gracefully when it's offline.

Install (KF6 — verified on KDE Plasma 6):

```bash
cd dolphin-plugin
cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON
cmake --build build -j$(nproc)
sudo cmake --install build   # .so + service metadata
# restart Dolphin (or log out/in)
```

## Conflicts & offline work

- **Offline:** edits queue in `pending_actions` and retry with exponential
  backoff when the server is reachable again.
- **Simultaneous edits:** if you edited offline while someone else committed,
  your file is preserved as `name.conflict-<you>-<timestamp>.<ext>` — nothing
  is silently overwritten. Resolve manually or via `pdm-ui`.
- **Force unlock (admins):** `pdm-cli force-unlock <path>` or
  `POST /api/v1/locks/force` — audited in the server log and change feed.

## Version history & restore

Every commit is an immutable, content-addressed snapshot. History is visible
in `pdm-ui` / `pdm-cli history`; restore writes the chosen version back into
the vault as a new head (it does not rewrite history).

## Ignored files

Never synced: `~$*` (SolidWorks temp locks), `*.tmp`, `*.swp`, `*.bak`,
`*.orig`, `*~`, `.pdm/**`, `*.pdm-tmp*` (daemon internals), `.git/**`,
`.svn/**`, `target/**`, `node_modules/**`, `.DS_Store`, `Thumbs.db`,
`desktop.ini`. Extend via `ignore_patterns` in `client.toml`.

## Server administration

**Web UI:** open `http://<server>:8443/ui` — sign in with username+password (or
API token) to manage vaults, users, locks, and your password. Vaults created
there are the source of truth; clients reference them by vault ID.

The Files tab lists every file in a vault with its version, update time, and
deleted flag. Row actions let you **download** any version
(`GET /api/v1/files/download?vault_id=…&path=…&version=…`), **preview** text
files up to 1 MiB inline (`/api/v1/files/preview`), and browse **version
history** with per-version downloads. The UI live-refreshes via the SSE
change stream — no manual reload needed.

```bash
# list users / vaults / locks (admin token)
curl -H "Authorization: Bearer <admin-token>" http://server:8443/api/v1/admin/users
curl -H "Authorization: Bearer <admin-token>" "http://server:8443/api/v1/locks?vault_id=main"

# password login (web UI) — returns a 30-day session token
curl -X POST http://server:8443/api/v1/auth/login \
  -H 'content-type: application/json' \
  -d '{"username":"alice","password":"her-password"}'

# set/change your own password (any authenticated user)
curl -X POST http://server:8443/api/v1/auth/set_password \
  -H "Authorization: Bearer <token>" -H 'content-type: application/json' \
  -d '{"password":"new-password-8+"}'

# change feed (what changed since seq N)
curl -H "Authorization: Bearer <token>" "http://server:8443/api/v1/changes?vault_id=main&since_seq=0"

# live event stream (SSE)
curl -N -H "Authorization: Bearer <token>" "http://server:8443/api/v1/changes/stream?vault_id=main"
```

Backups run on the schedule in `server.toml [backup]` — each snapshot is a
self-contained copy of the DB + manifests + chunks under
`snapshot-<unix-ts>/`, rotated to `retain_snapshots`.
