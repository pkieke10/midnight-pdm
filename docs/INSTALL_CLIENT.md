# Install & Setup: Midnight PDM Clients

Each workstation needs three things: `pdm-daemon` (background agent),
optionally `pdm-cli` / `pdm-ui` / Dolphin plugin. All talk to the server over
HTTPS/HTTP and to each other over a local socket.

## Build & install the binaries

Easiest — the installer script builds release binaries, installs them to
`~/.local/bin` (on your PATH), and registers **Midnight PDM** in your
application menu (launches `pdm-ui`, whose setup wizard runs on first start):

```bash
./install.sh                    # user install, no sudo
PREFIX=/usr/local ./install.sh  # system-wide
SKIP_BUILD=1 ./install.sh       # reinstall without rebuilding
```

Or build manually:

```bash
cargo build --release -p pdm-daemon -p pdm-cli -p pdm-ui
# binaries: target/release/{pdm-daemon,pdm-cli,pdm-ui}
```

On Windows, build the same packages with the MSVC toolchain; binaries land in
`target\release\`.

Suggested install locations:

- **Linux:** `~/.local/bin/` (or `/usr/local/bin` for multi-user)
- **Windows:** `%LOCALAPPDATA%\Programs\MidnightPDM\` (per-user, no admin)

## Windows quick setup

**Installer (recommended):** grab `MidnightPDM-Setup-*.exe` from
[GitHub Releases](https://github.com/pkieke10/midnight-pdm/releases) — it
installs the binaries, a desktop shortcut, and logon autostart for
`pdm-daemon`. Then launch **Midnight PDM** and use the setup wizard
(server login → vault pick → local folder).

**Script:** `deploy\windows-setup.ps1` does the same from a repo clone or
release zip — it builds with cargo if present, otherwise downloads the
release zip:

```powershell
.\deploy\windows-setup.ps1 -Server https://pdm.example.com:8443 `
    -Username alice -Password <pw> -VaultPath D:\CAD_Vault
# or API token instead of -Password:
.\deploy\windows-setup.ps1 -Token <api-token> -Username alice -VaultPath D:\CAD_Vault
```

Password logins are exchanged for a 10-year device token automatically.
The script writes `%APPDATA%\pdm\client.toml`, adds the install dir to the
user PATH, and registers `pdm-daemon` in `HKCU\...\Run`.

## First-run setup

The easiest path is the GUI wizard (`pdm-ui`) or the CLI:

```bash
pdm-cli setup \
  --server https://pdm.example.lan:8443 \
  --token <your-user-token> \
  --username alice \
  --vault /home/alice/CAD_Vault \
  --auto-lock-exts .sldprt,.sldasm,.slddrw,.step,.stp
```

This writes `client.toml` (or use the **Setup** button in `pdm-ui` — saving
there automatically restarts `pdm-daemon` so new settings apply immediately):

| OS | Path |
|---|---|
| Linux | `~/.config/pdm/client.toml` (`$XDG_CONFIG_HOME/pdm/`) |
| Windows | `%APPDATA%\pdm\client.toml` |

Daemon state/cache (created automatically):

| OS | Path |
|---|---|
| Linux | `~/.local/share/pdm/daemon/` (`state.db`, `cache/cas/`) |
| Windows | `%LOCALAPPDATA%\pdm\daemon\` |

> The **vault path must be the folder users actually browse/edit** — e.g.
> `D:\CAD_Vault` on Windows, `~/CAD_Vault` on Linux. Everything inside it is
> synced; ignored patterns (`~$*`, `*.tmp`, `.git/`…) are never tracked.

## Run the daemon

### Linux — systemd user service (recommended)

```bash
mkdir -p ~/.config/systemd/user
cp deploy/pdm-daemon.service ~/.config/systemd/user/
# edit ExecStart if pdm-daemon isn't in ~/.local/bin
systemctl --user daemon-reload
systemctl --user enable --now pdm-daemon
systemctl --user status pdm-daemon
loginctl enable-linger "$USER"   # keep running after logout (optional)
```

### Linux — manual / desktop session

```bash
pdm-daemon &        # or add to your desktop autostart (.desktop file)
```

### Windows — Task Scheduler / startup

Run `pdm-daemon.exe` at logon:

- **Task Scheduler** → Create Task → Trigger: *At log on* → Action:
  `C:\Program Files\MidnightPDM\pdm-daemon.exe`
- Or shell: `shell:startup` → create a shortcut to `pdm-daemon.exe`.

The daemon serves local IPC at `\\.\pipe\pdm-daemon-<user>` automatically.

## Verify the client

```bash
pdm-cli status        # daemon status, vault path, pending actions
pdm-cli files         # tracked files + sync/lock state
```

The daemon performs an **initial scan** of the vault on startup: every
existing file is chunked, uploaded (deduplicated), and committed as version 1
(or matched to an existing server version by content hash).

## KDE Dolphin plugin (Linux/KDE only)

Requires KF6 development packages:

```bash
sudo apt install extra-cmake-modules libkf6kio-dev qt6-base-dev   # Debian/Ubuntu
# Arch: pacman -S extra-cmake-modules kio qt6-base
```

Build & install:

```bash
cd dolphin-plugin
cmake -B build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON
cmake --build build
sudo cmake --install build    # installs libpdm_dolphin_plugin.so to kf6/kfileitemaction
```

Restart Dolphin. Right-click any file **inside the configured vault** to get
*PDM: Lock File(s) / Unlock & Sync / Sync Now / Open in Midnight PDM*.
Files outside the vault get no PDM entries.

## Windows Explorer extension (experimental)

`crates/pdm-shell-win` is a **scaffold**: it compiles only on Windows and has
not been release-tested. Build with:

```powershell
rustup target add x86_64-pc-windows-msvc
cd crates\pdm-shell-win
cargo build --release
```

See `crates/pdm-shell-win/README.md` for registration/signing notes. Until it
is production-ready, use `pdm-ui` / `pdm-cli` on Windows workstations.

## Multiple vaults / users on one machine

One `pdm-daemon` per OS user, one `client.toml` per user. Different users on
the same machine get separate sockets (`pdm-daemon-<user>.sock`) and state
dirs — no conflicts.
