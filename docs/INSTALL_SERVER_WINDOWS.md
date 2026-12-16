# Install Midnight PDM Server — Windows

`pdm-server` is a single Rust binary and runs fine on Windows Server or a
Windows 10/11 workstation acting as the team server. It stores everything in
one data directory — no external database required.

## 1. Install Rust (MSVC toolchain)

Download and run [rustup-init.exe](https://rustup.rs) and accept the
defaults — it installs the `x86_64-pc-windows-msvc` target automatically.

Verify:

```powershell
rustc --version
cargo --version
```

You will need the **Visual Studio C++ Build Tools** (the "Desktop development
with C++" workload) — rustup will warn you if they're missing; install them
from <https://visualstudio.microsoft.com/visual-cpp-build-tools/>.

## 2. Get the source and build

```powershell
git clone <your-repo-url> midnight-pdm
cd midnight-pdm
cargo build --release -p pdm-server
```

Output: `target\release\pdm-server.exe`.

> If you prefer not to build: copy the Linux binary is **not** an option —
> build natively, or run the server in WSL2 / Docker Desktop (see the Ubuntu
> guide + `deploy/docker-compose.yml`).

## 3. Create directories and config

```powershell
New-Item -ItemType Directory -Force C:\PDM\data, C:\PDM\config, C:\PDM\backups
Copy-Item deploy\server.toml C:\PDM\config\server.toml
Copy-Item target\release\pdm-server.exe C:\PDM\pdm-server.exe
```

Edit `C:\PDM\config\server.toml`:

```toml
[server]
bind_addr = "0.0.0.0:8443"
data_dir = "C:\\PDM\\data"
tls_cert_path = ""
tls_key_path = ""

[database]
driver = "sqlite"
sqlite_path = "C:\\PDM\\data\\pdm.db"

[storage]
backend = "local"
local_blobs_dir = "C:\\PDM\\data\\blobs"

[locks]
default_lease_ttl_secs = 7200
heartbeat_interval_secs = 60
allow_admin_force_unlock = true

[backup]
enabled = true
interval_minutes = 60
destination_dir = "C:\\PDM\\backups"
retain_snapshots = 168
```

## 4. TLS

Same as Linux: `pdm-server` does not terminate TLS in-process. Recommended
options on Windows:

- **Caddy for Windows** — simplest: `pdm.example.lan { reverse_proxy
  127.0.0.1:8443 }` then set `bind_addr = "127.0.0.1:8443"`.
- **IIS / ARR** or **nginx for Windows** as a reverse proxy.
- Trusted LAN only: run plain HTTP on `0.0.0.0:8443`.

## 5. First-run admin token

Set the environment variable before first start (it is only consumed when the
DB has zero users):

```powershell
$env:PDM_ADMIN_TOKEN = "<long-random-string>"
.\C:\PDM\pdm-server.exe --config C:\PDM\config\server.toml
```

Or start once without it — the server prints a generated admin token to the
console/log; save it.

## 6. Run as a service (pick one)

### Option A — Task Scheduler (no extra software)

1. Open **Task Scheduler** → Create Task.
2. General: "Run whether user is logged on or not", run as `SYSTEM` or a
   dedicated service account.
3. Triggers: "At startup".
4. Actions: Start a program
   - Program: `C:\PDM\pdm-server.exe`
   - Arguments: `--config C:\PDM\config\server.toml`
   - Start in: `C:\PDM`
5. Conditions: uncheck "Start only if on AC power".

To set `PDM_ADMIN_TOKEN` permanently for the service account:

```powershell
[Environment]::SetEnvironmentVariable("PDM_ADMIN_TOKEN", "<token>", "Machine")
```

(set it **before** the very first service start, then you can remove it —
the token is only used to create the admin user once.)

### Option B — NSSM (service wrapper)

```powershell
nssm install MidnightPDM "C:\PDM\pdm-server.exe" "--config C:\PDM\config\server.toml"
nssm set MidnightPDM AppDirectory C:\PDM
nssm set MidnightPDM AppEnvironmentExtra PDM_ADMIN_TOKEN=<token> RUST_LOG=info
nssm start MidnightPDM
```

## 7. Firewall

```powershell
New-NetFirewallRule -DisplayName "Midnight PDM" -Direction Inbound `
  -Protocol TCP -LocalPort 8443 -Action Allow
```

(If behind a TLS proxy on 443, allow 443 instead and bind the server to
localhost.)

## 8. Verify

```powershell
curl http://127.0.0.1:8443/api/v1/ping

# Web admin UI (vaults, users, locks, passwords):
#   http://<server>:8443/
```
curl -X POST http://127.0.0.1:8443/api/v1/auth/login `
  -H "content-type: application/json" `
  -d '{\"username\":\"admin\",\"token\":\"<admin-token>\"}'
```

Then create users/vaults exactly as in the Ubuntu guide (same REST API).

## Data locations (Windows)

| What | Path |
|---|---|
| Config | `C:\PDM\config\server.toml` |
| Database | `C:\PDM\data\pdm.db` |
| Chunks | `C:\PDM\data\blobs\<aa>\<bb>\<hash>` |
| Manifests | `C:\PDM\data\manifests\<hash>.json` |
| Backups | `C:\PDM\backups\snapshot-<unix-ts>\` |
| Binary | `C:\PDM\pdm-server.exe` |
| Logs | stdout → Task Scheduler history / NSSM logs |
