---
slug: /overview
title: Overview
description: What Midnight PDM is and how it fits together
---

Midnight PDM is a self-hosted product data management system for CAD files
(SolidWorks and friends) and general project files. It gives every workstation
a local copy of a shared vault with per-file locks, version history, conflict
preservation, and deduplicated storage.

## Components

| Component | Binary | Runs on |
|---|---|---|
| Server | `pdm-server` | Ubuntu/Windows server, Docker |
| Sync agent | `pdm-daemon` | Each client workstation |
| CLI | `pdm-cli` | Linux & Windows |
| Desktop app | `pdm-ui` | Linux & Windows (Slint) |
| Web UI | built into `pdm-server` | Any browser at `/ui` |
| Dolphin plugin | `pdm_dolphin_plugin` | Linux (KDE Plasma) |
| Explorer ext | `pdm-shell-win` | Windows *(experimental)* |

## How it works

The workflow is lock → edit → unlock/check-in. Tracked files stay read-only
unless the current device holds the server lock. Unlock checks in the local
file as an immutable version; manual sync reconciles local state and pulls
remote versions. Files are chunked (FastCDC), hashed (BLAKE3), and compressed
(zstd) before upload, so identical chunks are stored once on the server.

**Next:** [Getting started](/getting-started) →
[Install the server](/install/server-ubuntu) →
[Set up a client](/install/client)
