---
title: Troubleshooting
description: Common issues and where to look
---

## "daemon unreachable" in pdm-ui

1. Is `pdm-daemon` running? `systemctl --user status pdm-daemon` (Linux) or
   check Task Manager / `pdm-cli status` (Windows).
2. On Linux, `Restart=always` is required in the systemd unit — the daemon
   self-respawns on config reload and a clean `exit(0)` won't restart under
   `on-failure`.
3. `pdm-ui` auto-spawns `pdm-daemon` next to itself if it isn't running.

## Stale file list (files shown but folder is empty)

Edits made **while the daemon was down** aren't seen until a reconciliation.
Click **Refresh** to reconcile disk vs. tracked state and pull server changes.
To check in local edits, lock the file and choose **Unlock & Sync**. A file
removed locally without a lock remains a local-only change until you lock and
check it in. If the vault is badly drifted, **Reset & Pull** wipes local files
and re-downloads everything from the server.

## Login/token doesn't persist

Fixed in v0.3.2 — password-login session tokens were being clobbered by the
wizard's empty token field. If you're on an older build, re-run **Setup →
Sign in → Save & Start** once after upgrading.

## pdm-ui won't start (Windows)

Release builds are GUI-subsystem — no console output. v0.3.2+ writes a log to
`%APPDATA%\pdm\pdm-ui.log` (rotates at 1 MiB); panics are written there too.
Common cause on VMs/remote desktops: no OpenGL for the GPU renderer — the
fallback is Slint's software renderer.

## Server logs

- systemd: `journalctl -u pdm-server -f`
- File log (dev installs): the server logs to stdout/journal.

## Locks stuck?

Leases auto-expire (default 2h TTL, heartbeated while the daemon runs). An
admin can force-unlock from the web UI Locks tab or `pdm-cli force-unlock`.

## Where things live

| What | Linux | Windows |
|---|---|---|
| Client config | `~/.config/pdm/client.toml` | `%APPDATA%\pdm\client.toml` |
| Daemon state | `~/.local/share/pdm/daemon/` | `%LOCALAPPDATA%\pdm\daemon\` |
| UI log | — | `%APPDATA%\pdm\pdm-ui.log` |
| Server data | `/var/lib/pdm-server/` or `./pdm-data` | `C:\PDM\data` |
