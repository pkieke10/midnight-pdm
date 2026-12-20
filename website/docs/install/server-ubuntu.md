---
title: Server — Ubuntu
description: Install pdm-server on Ubuntu Server 22.04/24.04 (or Docker)
---

Native install on Ubuntu Server (or any Debian-family Linux). Docker is
covered at the end.

## 1. Prerequisites

```bash
sudo apt update
sudo apt install -y build-essential pkg-config git curl

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version   # 1.89+ required for repository file locking
```

For a source build, install Node.js 20 or newer and npm as well. They are
needed to build the browser UI that is embedded in the server binary.

`rusqlite` uses the `bundled` feature — no system SQLite/PostgreSQL dev
packages needed.

## 2. Source & build

```bash
git clone https://github.com/pkieke10/midnight-pdm.git
cd midnight-pdm
(cd webui && npm ci && npm run build)
cargo build --release -p pdm-server
```

Or download the `pdm-server` binary from
[GitHub Releases](https://github.com/pkieke10/midnight-pdm/releases).

## 3. Service user & directories

```bash
sudo useradd -r -s /usr/sbin/nologin -d /var/lib/pdm-server pdm
sudo mkdir -p /etc/pdm /var/lib/pdm-server /mnt/backups/pdm
sudo install -m 755 target/release/pdm-server /usr/local/bin/pdm-server
sudo cp deploy/server.toml /etc/pdm/server.toml
sudo chown -R pdm:pdm /var/lib/pdm-server
sudo chown pdm:pdm /mnt/backups/pdm
```

## 4. Configure `server.toml`

```toml
[server]
bind_addr = "0.0.0.0:8443"
data_dir = "/var/lib/pdm-server"

[database]
driver = "sqlite"
sqlite_path = "/var/lib/pdm-server/pdm.db"

[storage]
backend = "local"
local_blobs_dir = "/var/lib/pdm-server/blobs"

[locks]
default_lease_ttl_secs = 7200
allow_admin_force_unlock = true

[backup]
enabled = true
interval_minutes = 60
destination_dir = "/mnt/backups/pdm"
retain_snapshots = 168
gc_grace_hours = 24
```

**TLS:** `pdm-server` doesn't terminate TLS in-process — put Caddy/Nginx in
front for production. On a trusted LAN, HTTP on 8443 is fine to start.

## 5. First-run admin credentials

Set before first start (via systemd `Environment=` lines or env vars):

- `PDM_ADMIN_TOKEN` — API token for the bootstrap `admin` user
- `PDM_ADMIN_PASSWORD` — optional web-UI password (min 8 chars)

Without them, a random token is generated and printed **once** to the
journal — copy it immediately.

## 6. TLS reverse proxy (recommended)

Caddyfile:

```
pdm.example.lan {
    reverse_proxy 127.0.0.1:8443
}
```

Then set `bind_addr = "127.0.0.1:8443"`.

## 7. systemd service

```bash
sudo cp deploy/pdm-server.service /etc/systemd/system/pdm-server.service
sudo systemctl daemon-reload
sudo systemctl enable --now pdm-server
journalctl -u pdm-server -f
```

## 8. Verify

```bash
curl http://127.0.0.1:8443/api/v1/ping   # -> ok
```

Web UI: `http://<server>:8443/ui` — manage vaults, users, locks, files,
versions, and your password. Administrators can open **Storage & Backups** to check disk usage, create and verify backups, and preview garbage collection. See the [storage and backup guide](../storage-backups.md).

## 9. Vaults & users

A default vault `main` is created on first run. Create more via the web UI
(Vaults tab) or:

```bash
curl -X POST http://127.0.0.1:8443/api/v1/vaults \
  -H "Authorization: Bearer <admin-token>" \
  -H 'content-type: application/json' -d '{"name":"electronics"}'
```

Roles: `admin` (users/vaults/force-unlock), `member` (read/write),
`readonly` (download/status only).

```bash
sudo ufw allow 8443/tcp
```

## Docker alternative

```bash
cd deploy
export PDM_ADMIN_TOKEN="$(openssl rand -hex 32)"
docker compose up -d
```

Uses `deploy/Dockerfile.server` + `docker-compose.yml`; data persists in
`pdm_data` / `pdm_backups` volumes. For protection against disk failure, bind-mount an independent backup drive at `/mnt/backups/pdm` inside the container. Give UID 10001 write access to that mount.

## Data locations

| What | Path |
|---|---|
| Config | `/etc/pdm/server.toml` |
| Database | `/var/lib/pdm-server/pdm.db` |
| Chunks | `/var/lib/pdm-server/blobs/<aa>/<bb>/<hash>` |
| Manifests | `/var/lib/pdm-server/manifests/<hash>.json` |
| Backups | `/mnt/backups/pdm/backup-repository/` |
| Binary | `/usr/local/bin/pdm-server` |
| Logs | `journalctl -u pdm-server` |
