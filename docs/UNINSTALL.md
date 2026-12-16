# Uninstalling Midnight PDM

Uninstalling is safe at any level — the server keeps all history in its data
directory, and clients can be removed without affecting the server or other
workstations.

## Uninstall a client (Linux)

```bash
# 1. Stop and disable the daemon
systemctl --user disable --now pdm-daemon
rm ~/.config/systemd/user/pdm-daemon.service
systemctl --user daemon-reload

# 2. Remove binaries
rm -f ~/.local/bin/pdm-daemon ~/.local/bin/pdm-cli ~/.local/bin/pdm-ui
# (if installed system-wide: sudo rm /usr/local/bin/pdm-*)

# 3. Remove config and state
rm -rf ~/.config/pdm
rm -rf ~/.local/share/pdm

# 4. (Optional) Dolphin plugin
cd dolphin-plugin && sudo cmake --install build --component Unspecified 2>/dev/null || \
  sudo rm -f /usr/lib/qt6/plugins/kf6/kfileitemaction/libpdm_dolphin_plugin.so
sudo rm -f /usr/share/kservices5/pdmfileitemaction.desktop 2>/dev/null
```

Your **vault files are untouched** — they live wherever you pointed
`vault_path`.

## Uninstall a client (Windows)

```powershell
# 1. Stop the daemon
Get-Process pdm-daemon -ErrorAction SilentlyContinue | Stop-Process -Force
Unregister-ScheduledTask -TaskName "MidnightPDM-Client" -Confirm:$false  # if used
# or delete the shortcut in shell:startup

# 2. Remove binaries
Remove-Item "C:\Program Files\MidnightPDM" -Recurse -Force

# 3. Remove config/state
Remove-Item "$env:APPDATA\pdm" -Recurse -Force
Remove-Item "$env:LOCALAPPDATA\pdm" -Recurse -Force
```

## Uninstall the server (Ubuntu)

```bash
# 1. Stop & disable
sudo systemctl disable --now pdm-server
sudo rm /etc/systemd/system/pdm-server.service
sudo systemctl daemon-reload

# 2. Remove binary & config
sudo rm /usr/local/bin/pdm-server
sudo rm -rf /etc/pdm

# 3. Remove data — THIS DELETES ALL FILE HISTORY AND BLOBS
#    Back up first if you need it: sudo cp -a /var/lib/pdm-server /backup/
sudo rm -rf /var/lib/pdm-server
sudo rm -rf /mnt/backups/pdm        # backup snapshots

# 4. Docker alternative
cd deploy && docker compose down -v   # -v also deletes the volumes!
```

> ⚠️ Step 3 is irreversible. Without `/var/lib/pdm-server` there is no way to
> recover file versions — export/restore anything you need first (see
> `pdm-cli restore` / the `/api/v1/manifests` endpoints).

## Uninstall the server (Windows)

```powershell
# 1. Stop the service/task
Stop-Service MidnightPDM -ErrorAction SilentlyContinue   # if using a service
Unregister-ScheduledTask -TaskName "MidnightPDM" -Confirm:$false  # if scheduled

# 2. Remove files
Remove-Item "C:\PDM" -Recurse -Force
```

## What data remains where

| Location | Contents | Removed by |
|---|---|---|
| Server `data_dir` (`/var/lib/pdm-server`, `C:\PDM\data`) | DB, chunks, manifests — **the vault history** | server uninstall step 3 |
| Server `backup destination` | snapshot copies | server uninstall step 3 |
| Client `state_dir` (`~/.local/share/pdm`, `%LOCALAPPDATA%\pdm`) | local file states, chunk cache, offline queue | client uninstall step 3 |
| Client `config_dir` (`~/.config/pdm`, `%APPDATA%\pdm`) | `client.toml` (contains your **auth token**) | client uninstall step 3 |
| Vault folder itself | your actual working files | never touched by uninstall |

## Removing a single user (server stays)

There is no `DELETE /users` endpoint yet — remove the user's row directly:

```bash
sqlite3 /var/lib/pdm-server/pdm.db \
  "DELETE FROM users WHERE username='alice';"
```

Then restart `pdm-server` (or just let the change take effect — lookups are
per-request). The user's locks expire naturally; force-release any stuck ones
via `POST /api/v1/locks/force` as admin.
