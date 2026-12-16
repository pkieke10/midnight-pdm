# Install Midnight PDM Server — Ubuntu Server

These instructions install `pdm-server` natively on Ubuntu Server 22.04/24.04
(or any Debian-family Linux). Docker is covered at the end as an alternative.

## 1. Install build prerequisites

```bash
sudo apt update
sudo apt install -y build-essential pkg-config git curl
```

You also need the **Rust toolchain**. The easiest option:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version   # 1.85+ recommended
```

> Midnight PDM uses `rusqlite` with the `bundled` feature, so no system
> SQLite/PostgreSQL dev packages are required.

## 2. Get the source

```bash
git clone <your-repo-url> midnight-pdm
cd midnight-pdm
```

Or copy the repository directory to the server.

## 3. Build the release binary

```bash
cargo build --release -p pdm-server
```

Output: `target/release/pdm-server` (a single static-ish binary, ~10–20 MB).

## 4. Create the service user and directories

```bash
sudo useradd -r -s /usr/sbin/nologin -d /var/lib/pdm-server pdm
sudo mkdir -p /etc/pdm /var/lib/pdm-server
sudo cp target/release/pdm-server /usr/local/bin/pdm-server
sudo chown -R pdm:pdm /var/lib/pdm-server
sudo chmod 755 /usr/local/bin/pdm-server
```

## 5. Configure `server.toml`

```bash
sudo cp deploy/server.toml /etc/pdm/server.toml
sudo $EDITOR /etc/pdm/server.toml
```

Minimum changes:

```toml
[server]
bind_addr = "0.0.0.0:8443"          # or your LAN IP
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
destination_dir = "/mnt/backups/pdm"   # must exist & be writable by pdm
retain_snapshots = 168
```

**TLS note:** `pdm-server` does not terminate TLS in-process yet. For
production, put Caddy/Nginx/Traefik in front (see step 7). On a trusted LAN,
plain HTTP on port 8443 is acceptable for initial deployment.

## 6. First-run admin token

On first start, if the database has no users, `pdm-server` creates an `admin`
user. Set its token explicitly:

```bash
# in /etc/systemd/system/pdm-server.service (see step 8) add:
#   Environment=PDM_ADMIN_TOKEN=<long-random-string>
```

If you don't set it, the server generates a random token and prints it to the
journal (`journalctl -u pdm-server`) — copy it immediately; it is shown only
once at creation.

To also give the bootstrap admin a **web-UI password** on first run, add:

```
Environment=PDM_ADMIN_PASSWORD=<password-min-8-chars>
```

## 7. (Recommended) TLS via reverse proxy

Example Caddyfile:

```
pdm.example.lan {
    reverse_proxy 127.0.0.1:8443
}
```

Then bind the server to localhost only:

```toml
bind_addr = "127.0.0.1:8443"
```

## 8. Install the systemd service

```bash
sudo cp deploy/pdm-server.service /etc/systemd/system/pdm-server.service
sudo systemctl daemon-reload
sudo systemctl enable --now pdm-server
sudo systemctl status pdm-server
journalctl -u pdm-server -f        # watch logs
```

The bundled `deploy/pdm-server.service` already contains hardening directives
and expects `/etc/pdm/server.toml` and `/usr/local/bin/pdm-server`.

## 9. Verify

```bash
curl http://127.0.0.1:8443/api/v1/ping
# -> midnight-pdm ok

# Web admin UI (vaults, users, locks, passwords):
#   http://<server>:8443/
```

curl -X POST http://127.0.0.1:8443/api/v1/auth/login \
  -H 'content-type: application/json' \
  -d '{"username":"admin","token":"<your-admin-token>"}'
# -> {"user_id":"...","username":"admin","role":"admin"}
```

## 10. Create vault(s) and users

A default vault named `main` is created automatically on first run. Create
more:

```bash
curl -X POST http://127.0.0.1:8443/api/v1/vaults \
  -H "Authorization: Bearer <admin-token>" \
  -H 'content-type: application/json' \
  -d '{"name":"electronics"}'
```

Create member users (returns the user's token **once** — save it):

```bash
curl -X POST http://127.0.0.1:8443/api/v1/admin/users \
  -H "Authorization: Bearer <admin-token>" \
  -H 'content-type: application/json' \
  -d '{"username":"alice","role":"member"}'
```

Roles: `admin` (can force-unlock, manage users/vaults), `member` (read/write),
`readonly` (download/status only).

## 11. Firewall

```bash
sudo ufw allow 8443/tcp        # or 443 if behind a TLS proxy on 443
```

## Alternative: Docker

```bash
cd deploy
PDM_ADMIN_TOKEN=<long-random> docker compose up -d
```

Uses `deploy/Dockerfile.server` + `docker-compose.yml`. Data persists in the
`pdm_data` and `pdm_backups` volumes. Adjust `server.toml` before starting.

## Data locations (Ubuntu)

| What | Path |
|---|---|
| Config | `/etc/pdm/server.toml` |
| Database | `/var/lib/pdm-server/pdm.db` (+ `-wal`, `-shm`) |
| Chunks | `/var/lib/pdm-server/blobs/<aa>/<bb>/<hash>` |
| Manifests | `/var/lib/pdm-server/manifests/<hash>.json` |
| Backups | `/mnt/backups/pdm/snapshot-<unix-ts>/` |
| Binary | `/usr/local/bin/pdm-server` |
| Logs | `journalctl -u pdm-server` |
