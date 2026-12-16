# Midnight PDM Documentation

- [Install: Server on Ubuntu Server](INSTALL_SERVER_UBUNTU.md)
- [Install: Server on Windows](INSTALL_SERVER_WINDOWS.md)
- [Install & Setup: Clients (Linux & Windows)](INSTALL_CLIENT.md)
- [Using Midnight PDM](USAGE.md)
- [Uninstalling](UNINSTALL.md)

## Components at a glance

| Component | Binary | Runs on |
|---|---|---|
| `pdm-server` | central backend (REST API, locks, blobs, SQLite) | Ubuntu Server, Windows Server, Docker |
| `pdm-daemon` | per-workstation background sync/lock agent | Linux & Windows clients |
| `pdm-cli` | command-line client | Linux & Windows |
| `pdm-ui` | egui desktop app | Linux & Windows |
| `pdm_dolphin_plugin` | KDE Dolphin context menu | Linux (KDE Plasma) |
| `pdm_shell_win` | Windows Explorer extension | Windows *(experimental)* |
