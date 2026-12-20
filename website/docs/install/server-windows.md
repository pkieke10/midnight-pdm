---
title: Server — Windows
description: Install pdm-server on Windows Server or a Windows workstation
---

`pdm-server` is a single Rust binary — it runs fine on Windows Server or a
Windows 10/11 box acting as the team server. Everything lives in one data
directory; no external database.

## 1. Rust (MSVC toolchain)

Install [rustup-init.exe](https://rustup.rs) with defaults, plus the
**Visual Studio C++ Build Tools** ("Desktop development with C++" workload).

```powershell
rustc --version
```

Or skip building: download `pdm-server.exe` from
[GitHub Releases](https://github.com/pkieke10/midnight-pdm/releases).

## 2. Layout

```
C:\PDM\
  pdm-server.exe
  config\server.toml
  data\           # pdm.db, blobs\, manifests\
  backups\
```

`server.toml` example:

```toml
[server]
bind_addr = "0.0.0.0:8443"
data_dir = "C:\\PDM\\data"

[database]
driver = "sqlite"
sqlite_path = "C:\\PDM\\data\\pdm.db"

[storage]
backend = "local"
local_blobs_dir = "C:\\PDM\\data\\blobs"

[backup]
enabled = true
interval_minutes = 60
destination_dir = "C:\\PDM\\backups"
retain_snapshots = 168
gc_grace_hours = 24
```

For disk-failure protection, set the backup destination to a dedicated folder on a separate drive. See the [storage and backup guide](../storage-backups.md).

The server does not terminate TLS itself. Keep direct HTTP access on a
trusted network or put the server behind a TLS reverse proxy before allowing
connections from outside that network.

Set `PDM_ADMIN_TOKEN` (and optionally `PDM_ADMIN_PASSWORD`) before first
start.

## 3. Run as a service

**Task Scheduler:** Create Task → run at startup, whether logged on or not →
action `C:\PDM\pdm-server.exe --config C:\PDM\config\server.toml`, start in
`C:\PDM`. Set `PDM_ADMIN_TOKEN` as a Machine env var *before* first start.

**NSSM alternative:**

```powershell
nssm install MidnightPDM "C:\PDM\pdm-server.exe" "--config C:\PDM\config\server.toml"
nssm set MidnightPDM AppDirectory C:\PDM
nssm set MidnightPDM AppEnvironmentExtra PDM_ADMIN_TOKEN=<token> RUST_LOG=info
nssm start MidnightPDM
```

## 4. Firewall & verify

```powershell
New-NetFirewallRule -DisplayName "Midnight PDM" -Direction Inbound `
  -Protocol TCP -LocalPort 8443 -Action Allow

curl http://127.0.0.1:8443/api/v1/ping
```

Web UI: `http://<server>:8443/ui`. Vault/user management is identical to the
Ubuntu guide — same REST API.

## Data locations

| What | Path |
|---|---|
| Config | `C:\PDM\config\server.toml` |
| Database | `C:\PDM\data\pdm.db` |
| Chunks | `C:\PDM\data\blobs\<aa>\<bb>\<hash>` |
| Manifests | `C:\PDM\data\manifests\<hash>.json` |
| Backups | `C:\PDM\backups\backup-repository\` |
| Binary | `C:\PDM\pdm-server.exe` |
| Logs | Task Scheduler history / NSSM logs |
