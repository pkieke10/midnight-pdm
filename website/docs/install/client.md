---
title: Clients
description: Install pdm-daemon, pdm-cli, pdm-ui on Linux & Windows workstations
---

Each workstation needs `pdm-daemon` (background agent) plus optionally
`pdm-cli`, `pdm-ui`, or the Dolphin plugin. All talk to the server over
HTTP(S) and to each other over a local socket.

## Binaries

Easiest — `./install.sh` builds release binaries, installs to `~/.local/bin`
(on PATH), and registers **Midnight PDM** in the app menu (Slint UI, setup
wizard on first launch):

```bash
./install.sh                    # user install, no sudo
PREFIX=/usr/local ./install.sh  # system-wide
SKIP_BUILD=1 ./install.sh       # reinstall without rebuilding
```

Manual build:

```bash
cargo build --release -p pdm-daemon -p pdm-cli -p pdm-ui
```

**Windows:** grab `MidnightPDM-Setup-*.exe` from
[GitHub Releases](https://github.com/pkieke10/midnight-pdm/releases) — it
installs binaries, a desktop shortcut, and daemon autostart. Or run
`deploy\windows-setup.ps1` from a clone/release zip.

## First-run setup

The `pdm-ui` **Setup** wizard (or `pdm-cli setup`) walks through:

1. Server URL + sign-in (password → session token, or API token)
2. Vault picker (vaults live on the server — pick or create)
3. Local vault folder + auto-lock extensions

```bash
pdm-cli setup \
  --server https://pdm.example.lan:8443 \
  --token <token> --username alice \
  --vault /home/alice/CAD_Vault \
  --auto-lock-exts .sldprt,.sldasm,.slddrw,.step,.stp
```

Config & state locations:

| OS | Config | Daemon state |
|---|---|---|
| Linux | `~/.config/pdm/client.toml` | `~/.local/share/pdm/daemon/` |
| Windows | `%APPDATA%\pdm\client.toml` | `%LOCALAPPDATA%\pdm\daemon\` |

> The vault path must be the folder users actually browse/edit. Everything
> inside is synced; ignored patterns (`~$*`, `*.tmp`, `.git/`…) are skipped.

## Run the daemon

**Linux — systemd user service (recommended):**

```bash
mkdir -p ~/.config/systemd/user
cp deploy/pdm-daemon.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now pdm-daemon
loginctl enable-linger "$USER"   # optional: survive logout
```

**Windows:** the installer registers logon autostart; otherwise Task
Scheduler → at log on → `pdm-daemon.exe`, or a shortcut in `shell:startup`.

The daemon serves local IPC automatically (`pdm-daemon-<user>.sock` on
Linux, `\\.\pipe\pdm-daemon-<user>` on Windows).

## Verify

```bash
pdm-cli status     # daemon + connection status
pdm-cli files      # tracked files & sync/lock state
```

On startup the daemon reconciles the local folder with tracked server files
and pulls remote changes. Local edits are not checked in by the scan or by
manual Sync. Lock the file, edit it, and choose **Unlock & Sync** to publish a
new version. New files configured for auto-lock extensions are locked when
created; they are still checked in on unlock.

## KDE Dolphin plugin (Linux/KDE)

```bash
sudo apt install extra-cmake-modules libkf6kio-dev qt6-base-dev
cd dolphin-plugin
cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON
cmake --build build && sudo cmake --install build
```

Restart Dolphin → right-click files **inside the vault** for
*PDM: Lock / Unlock & Sync / Sync Now*.

## Windows Explorer extension (experimental)

`crates/pdm-shell-win` compiles on Windows only and is not release-tested —
use `pdm-ui`/`pdm-cli` until it is.

## Multiple users on one machine

One daemon per OS user, one `client.toml` each — separate sockets and state
dirs, no conflicts.
