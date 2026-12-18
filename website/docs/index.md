---
slug: /overview
title: Overview
description: What Midnight PDM is and how it fits together
---

Midnight PDM is a self-hosted product data management system for CAD files
(SolidWorks and friends) and general project files. It gives every workstation
a live, server-authoritative copy of the vault — with automatic versioning,
checkout locks, conflict handling, and deduplicated storage.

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

Files are chunked (FastCDC), hashed (BLAKE3) and compressed (zstd) before
upload — identical chunks are stored once on the server. The daemon watches
the vault folder, commits new versions automatically, applies remote changes,
and enforces server-side locks by making conflicting files read-only.

**Next:** [Getting started](/getting-started) →
[Install the server](/install/server-ubuntu) →
[Set up a client](/install/client)
