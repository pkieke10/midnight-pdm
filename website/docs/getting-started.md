---
title: Getting started
description: Concepts and a 5-minute quickstart
---

## Concepts

- **Vault** — a folder on each workstation that mirrors a server-side vault.
  Everything inside is synced; ignored patterns (`~$*`, `*.tmp`, `.git/`…)
  are never tracked.
- **Server** (`pdm-server`) — single source of truth: users, vaults, file
  versions, locks, and the content-addressed chunk store. SQLite by default.
- **Daemon** (`pdm-daemon`) — per-workstation background agent. Watches the
  vault folder, commits changes, applies remote updates, heartbeats locks.
- **Lock** — a server-side lease on a file. The holder's copy stays writable;
  everyone else's copy is made read-only until release or expiry.
- **Version** — every commit is an immutable snapshot. Restore writes an old
  version back as a new head; history is never rewritten.

## Quickstart

1. **Run a server** — see [Ubuntu](/install/server-ubuntu) or
   [Windows](/install/server-ubuntu) install guides. On first boot it
   creates an `admin` user (token via `PDM_ADMIN_TOKEN` or the journal).
2. **Open the web UI** at `http://<server>:8443/ui`, sign in, and create a
   vault (or use the pre-created `main`).
3. **Install a client** — [client setup](/install/client). The
   `pdm-ui` setup wizard walks you through server login → vault → folder.
4. **Edit files** — saves sync automatically (~1s debounce). Right-click or
   use the app for Lock / Unlock / History.

That's it — SolidWorks never needs a plugin; PDM works through the
filesystem.
