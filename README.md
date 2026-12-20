# Midnight PDM

![Midnight PDM](assets/midnight-pdm.png)

[![CI](https://github.com/pkieke10/midnight-pdm/actions/workflows/ci.yml/badge.svg)](https://github.com/pkieke10/midnight-pdm/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/pkieke10/midnight-pdm)](https://github.com/pkieke10/midnight-pdm/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Midnight PDM is a self-hosted file locking and versioning system for CAD and
engineering teams. It works with ordinary files on disk and does not need a
SolidWorks add-in.

The open-source workflow is simple: **lock a file, edit it locally, then
unlock it to check in the new version**. Teammates can sync the shared version
from the server. Local changes are not published while the file is unlocked.

## Features

- Per-file checkout locks with server leases and local read-only protection.
- Check-in on unlock, with server-side lock validation.
- Immutable file history, restore, and named checkpoints.
- Content-defined chunking, BLAKE3 verification, and deduplicated storage.
- Linux and Windows client binaries, CLI, desktop app, and self-hosted server.
- Browser-based administration and optional incremental server backups.
- Linux KDE Dolphin actions. The Windows Explorer extension is experimental
  and is not included in the standard build.

Midnight PDM treats files as bytes. It does not parse CAD geometry, rewrite
references, or require a CAD-specific plugin. macOS is not currently a tested
platform.

## How it works

```text
Desktop app / CLI ── local IPC ──> pdm-daemon ── HTTP(S) ──> pdm-server
                                     │                         │
                              local vault files           SQLite + blobs
```

The daemon watches the configured vault and applies remote versions. When a
device holds a file lock, that local file is writable. On **Unlock & Sync**,
the daemon chunks and hashes the saved file, uploads missing chunks, commits a
new immutable version, and releases the lock. A failed check-in keeps the lock
and local edit available for retry.

See the [architecture guide](website/docs/about/architecture.md) for more
detail.

## Quick start

### 1. Start a server

For a local development server:

```bash
cd webui && npm ci && npm run build
cd ..
export PDM_ADMIN_TOKEN="$(openssl rand -hex 32)"
cargo run -p pdm-server -- --config deploy/server.dev.toml
```

For a persistent self-hosted server, follow the
[Ubuntu](website/docs/install/server-ubuntu.md) or
[Windows](website/docs/install/server-windows.md) guide. The server's web UI
is available at `http://<server>:8443/ui`. Use the value of
`PDM_ADMIN_TOKEN` as the bootstrap administrator token during first-run setup.

### 2. Create an account and vault

Sign in to the web UI as the bootstrap administrator. Create a vault and a
member account, then copy the member's API token. Keep tokens private.

### 3. Install and configure a client

On Linux, install from a source checkout:

```bash
./install.sh
pdm-ui
```

The setup wizard connects to the server, selects a vault, and configures the
local vault folder. You can also configure it with the CLI:

```bash
pdm-cli setup \
  --server https://pdm.example.com \
  --token <your-api-token> \
  --username alice \
  --vault /home/alice/CAD-Vault \
  --vault-id <vault-id>
```

For Windows installers and service setup, see the
[client installation guide](website/docs/install/client.md).

### 4. Lock, edit, and check in

```bash
pdm-cli lock Parts/Bracket.sldprt
# Edit and save the file while the lock is held.
pdm-cli unlock Parts/Bracket.sldprt
pdm-cli status
```

The desktop app provides the same Lock and **Unlock & Sync** actions. See the
[daily workflow](website/docs/usage.md) for sync states, history, and recovery.

## Build from source

Requirements: stable Rust, Node.js 20 or newer for the embedded web UI, and
the native libraries required by Slint on your Linux distribution. See
[contributing](CONTRIBUTING.md) for platform packages and full checks.

```bash
cd webui && npm ci && npm run build
cd ..
cargo build --workspace --locked
```

`pdm-shell-win` is intentionally excluded from the Cargo workspace; it needs
the Windows MSVC target and remains experimental.

## Documentation

- [Getting started](website/docs/getting-started.md)
- [Server installation](website/docs/install/server-ubuntu.md)
- [Client installation](website/docs/install/client.md)
- [Daily usage](website/docs/usage.md)
- [Storage and backups](website/docs/storage-backups.md)
- [Troubleshooting](website/docs/troubleshooting.md)

## Contributing and support

Bug reports, documentation fixes, and code contributions are welcome. Start
with [CONTRIBUTING.md](CONTRIBUTING.md), review the
[code of conduct](CODE_OF_CONDUCT.md), or open an issue for help.

Please report security vulnerabilities privately; see [SECURITY.md](SECURITY.md).

## Security note

The bundled server does not terminate TLS itself. For deployments outside a
trusted private network, put it behind a TLS reverse proxy and use a strong
bootstrap token. See the server installation guide before exposing it to the
internet.

## License

Midnight PDM is dual-licensed under either the MIT License or the Apache
License, Version 2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).
