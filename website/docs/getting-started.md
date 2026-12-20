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
  vault folder, applies remote updates, tracks local edits, and heartbeats
  locks.
- **Lock** — a server-side lease on a file. The holder's copy stays writable;
  everyone else's copy is made read-only until release or expiry.
- **Version** — each check-in is an immutable snapshot. Restore writes an old
  version into a locked working copy, then check it in on unlock; history is
  never rewritten.

## Quickstart

1. **Run a server** — see the [Ubuntu](/install/server-ubuntu) or
   [Windows](/install/server-windows) install guide. On first boot it creates
   an `admin` user. Set `PDM_ADMIN_TOKEN` or save the generated token from the
   server log.
2. **Open the web UI** at `http://<server>:8443/ui`, sign in, and create a
   vault and a member account.
3. **Install a client** — [client setup](/install/client). The
   `pdm-ui` setup wizard walks you through server login → vault → folder.
4. **Lock a file, edit it, then choose Unlock & Sync.** The file is writable
   on the device holding the lock. The saved version is checked in before the
   lock is released. If check-in fails, the daemon keeps the lock and local
   edit so you can retry.

Midnight PDM works through the filesystem; it does not need a SolidWorks
plugin.
