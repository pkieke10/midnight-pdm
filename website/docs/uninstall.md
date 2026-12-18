---
title: Uninstalling
description: Remove Midnight PDM components cleanly
---

## Clients (Linux)

```bash
systemctl --user disable --now pdm-daemon pdm-ui 2>/dev/null
rm -f ~/.config/systemd/user/pdm-daemon.service \
      ~/.config/systemd/user/app-midnight*pdm*.service
systemctl --user daemon-reload
rm -f ~/.local/bin/pdm-{daemon,cli,ui,server}
rm -f ~/.local/share/applications/midnight-pdm.desktop
rm -rf ~/.config/pdm ~/.local/share/pdm
# optional: remove the vault folder contents you synced
```

## Clients (Windows)

Run **Settings → Apps → Midnight PDM → Uninstall**, or:

```powershell
& "C:\Program Files\MidnightPDM\uninstall.exe"   # if provided by installer
# otherwise manually:
Remove-Item "$env:APPDATA\pdm" -Recurse -Force
Remove-Item "$env:LOCALAPPDATA\pdm" -Recurse -Force
schtasks /Delete /TN "MidnightPDMDaemon" /F
Remove-Item "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run\MidnightPDMDaemon" -ErrorAction SilentlyContinue
```

## Server (Ubuntu)

```bash
sudo systemctl disable --now pdm-server
sudo rm /etc/systemd/system/pdm-server.service /usr/local/bin/pdm-server \
       /etc/pdm/server.toml
sudo systemctl daemon-reload
sudo userdel pdm 2>/dev/null
sudo rm -rf /var/lib/pdm-server /mnt/backups/pdm   # destroys all versions!
```

## Server (Windows)

Stop the service/task, then delete `C:\PDM\` (all data) and remove the
scheduled task / NSSM service.

> Deleting server data is irreversible — every file version and lock record
> lives there. Back up `pdm.db` + `blobs/` + `manifests/` first if needed.
