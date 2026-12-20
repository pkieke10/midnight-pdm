# Roadmap

Midnight PDM is focused on a small, reliable open-source workflow: lock one
file, edit it locally, and unlock it to check in the new shared version.

## Available now

- Self-hosted server with accounts, vaults, per-file leases, immutable
  history, and a browser administration UI.
- Linux and Windows command-line and desktop clients.
- Local file watching, lock-controlled write access, unlock check-in, and
  remote sync.
- Content-defined chunking, integrity verification, and incremental server
  backups.
- Optional Linux KDE Dolphin actions.

## Current areas of work

- Improve installation, upgrade, backup, restore, and recovery documentation
  using repeatable checks on supported platforms.
- Expand automated coverage for lock expiry, offline check-in retry,
  conflict recovery, and multi-client sync.
- Validate Windows client behavior and packaging on current Windows releases.
- Improve contributor workflows and CI feedback.

## Outside the open-source core

Private drafts, project or folder permissions, multi-file release approval,
staged handoff bundles, and advanced SolidWorks reference analysis are not
part of the core lock/edit/unlock workflow. The Windows Explorer extension is
experimental and may change independently.

Roadmap items are priorities, not delivery commitments. Proposals and
contributions are welcome through GitHub issues and pull requests.
