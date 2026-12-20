# Midnight PDM Open-Source Core Checklist

This assessment compares the current working tree with `Midnight_PDM_Features.pdf` and `Midnight_PDM_Feature_Checklist.pdf`. The PDFs are treated as product requirements and acceptance criteria; instructions in them (for example, “start with a disposable copy”) are test guidance, not instructions that change this task.

## Status key

- **Built** — the described behavior is present at the scope required by the checklist.
- **Partial** — related behavior exists, but misses a material requirement or is only available through a different workflow.
- **Missing** — no implementation of the required behavior was found.
- **Out of core** — this describes a premium or extended workflow and is not a requirement for the open-source core.

This is a source and documentation review, not a pass record for the two-PC acceptance tests. “Built” does not mean the PDF acceptance test has been run.

## Open-source core goal

The core workflow is deliberately small: a user locks a file, edits the local file while holding the lock, then unlocks it to sync the change to the server. The server keeps shared file history and teammates receive the latest shared version through sync. A local edit while unlocked must not be published; lock ownership is per device, and a failed check-in must retain the lock and local bytes until the change is safely shared.

The core does not require a separate private-draft lifecycle, multi-file release/change-set publication, recipient review and staged apply, project/folder ACLs, or project handoff bundles. Treat those as premium or extended product workflows. A lock is the shared edit gate: the user makes the local edit while holding it and the resulting version is shared at unlock.

### Excluded from core completion

| Checklist refs | Out-of-core feature |
| --- | --- |
| A1a (multiple roots/libraries), B2a | Multiple local project/library roots and independently selected subsets per workstation. One configured local vault is sufficient for core. |
| B3a | Separate private draft history that uploads before unlock and stays hidden from teammates. The core lock/edit/unlock flow defines when a shared edit is made. |
| B4a–B5c, and the shared-set portions of B6a–B8a | Review and publish multi-file change sets, recipient notifications, staged all-or-nothing apply, and shared-set activity/version state. |
| B6a–B7a | Publication-base validation, shared-set conflict review, and stale private-draft replay rules. Keep ordinary per-file lock, offline queue, and conflict safety in core; private-draft/set publication rules are excluded. |
| B7b | Coordination with disconnected secondary library drives; core has one configured local vault. |
| B1c, C1a–C1c | Project/folder-scoped grants, inherited effective-access preview, and enforcement. Core grants remain at vault scope. |
| C4a–C4b | Dependency manifests and coordinated project handoff/export to a clean workstation. |
| A6a, C5b | Restoring/exporting a project to a separate folder with a version list for handoff. In-place file restore remains core. |
| A7a (folder semantics), A7b | Folder-level recovery and explicit move/rename review. Per-file deletion history and sync remain core. |
| A8a–A8b (advanced tray controls) | Detailed tray health, pause/resume, and per-file retry controls are optional UI conveniences; basic daemon status and retryable sync remain core. |
| B8b | Organization-wide audit of share/apply/remove activity is an extended governance feature; file history remains the core revision record. |
| A5a (Windows Explorer extension), D1–D4 | Windows shell integration and advanced SolidWorks reference, where-used, isolated-assembly, and deliverable-freeze workflows. |

Items outside the core goal are retained below for traceability to the source assessment, but are labeled **Out of core** and omitted from the completion gates.

## Core lock/edit/unlock implementation

The working tree now enforces the central open-source contract in the daemon and server:

- Tracked files are read-only unless this device holds an active lease. Lock refresh at startup and during reconciliation restores the correct local permission state.
- Watcher events record local edits but do not upload them. Manual sync reconciles and pulls; it does not check in a local edit.
- Unlock checks in the current bytes while the lease is active, then releases the lease and makes the file read-only. A failed check-in keeps the lease and the local edit for retry.
- The server rejects a manifest commit unless the same user and device hold the active file lease. Direct deletion also checks lock ownership; deletion through the core flow occurs while unlocking a locally deleted, locked file.
- Restore requires the file lock and becomes a pending local edit, so the restored version is shared on unlock.

These code paths are implemented and covered by workspace and server tests. Full workspace test execution still has one sandbox-only Linux socket test failure (`Operation not permitted`); the affected IPC test needs a host run to provide acceptance evidence. This confirms the code gate only, not the PDF two-workstation acceptance scenarios.

## A / First test on one workstation

| Ref | Status | Remaining work |
| --- | --- | --- |
| A1a | **Built** | One local vault directory and server vault can be configured. Multiple project/library roots are an excluded extension. |
| A1b | **Missing** | Before enrollment, scan and preview file count, total size, exclusions, unreadable/inaccessible paths, and free space. Show errors rather than silently skipping them. |
| A2a | **Partial** | Existing files are watched in place within the configured vault, but there is no project enrollment guarantee or acceptance evidence for unchanged paths, attributes, part numbers, configurations, and CAD references. Add a no-write enrollment path and prove byte/path preservation. |
| A2b | **Partial** | Daemon state and server history live outside the vault, and uninstall docs leave the working vault alone. Define and verify the full uninstall/removal behavior, including Explorer integration and history location. |
| A3a | **Partial** | Watcher processes ordinary file changes, including CAD files, but file-type coverage is not presented or verified as an enrollment/capture contract. Explicitly support and demonstrate SolidWorks parts, assemblies, and drawings. |
| A3b | **Partial** | The watcher is generally file-type agnostic, so STEP, PDF, Excel, equations, and other files can be tracked. Document and demonstrate this coverage, including selected-file handling. |
| A3c | **Partial** | Default ignore patterns and extra patterns in client configuration exist. There is no user-facing view or editor for exclusions. Expose effective patterns and allow editing them before capture. |
| A4a | **Partial** | A debounce and commit pipeline exist, with file hashing and local conflict protection. Add an explicit stable-copy check/retry for busy or changing files, plus per-file delayed/missed capture reporting. |
| A4b | **Partial** | Startup reconciliation and periodic/manual sync scans exist. Report watcher backlog/reconciliation outcomes and flag versions that could not be captured; verify restart-during-save behavior. |
| A5a | **Out of core** | The core already exposes history in the desktop app, CLI, and web UI. Packaging a Windows Explorer context-menu extension is an optional platform integration. |
| A5b | **Partial** | History includes path/version metadata and UI details, but the required version-level device, user, size, and protection state are not all shown as a unified record. Add and display the missing metadata and distinguish local-only from server-verified versions. |
| A5c | **Built** | Named checkpoints with optional notes are attached to exact versions and shown in web history; checkpoints can be pinned. Desktop/CLI exposure and acceptance evidence remain future work. |
| A6a | **Built** | The client restores a selected version to the configured working path. Restore-to-another-folder with byte verification is an optional export/recovery workflow. |
| A6b | **Partial** | A restore encountering local edits preserves a conflict copy, but the UI does not require a clear replacement confirmation and a verified pre-replacement version. Add an explicit replace path with backup/confirmation and verify restored bytes. |
| A7a | **Partial** | Tracked file deletions become recoverable server history events. Improve browsing and restoring deleted files; folder-level deletion/recovery semantics are an extended workflow. |
| A7b | **Out of core** | Confirmed move records and same-name ambiguity review are extended change-management features. Core can sync the resulting per-file delete/add while preserving each file's history. |
| A8a | **Out of core** | Desktop already shows daemon health, pending work, errors, and file states. Expanded Windows tray capture metrics and low-space warnings are optional UI features. |
| A8b | **Out of core** | Manual sync/reconciliation and queued-work retry exist. Tray-specific pause/resume and retry controls are optional UI features. |

## B / First test with David and Tyler

| Ref | Status | Remaining work |
| --- | --- | --- |
| B1a | **Partial** | A central self-hosted service and client connection exist. Validate supported LAN and approved remote-connectivity deployment on TRE hardware. |
| B1b | **Partial** | Individual accounts and bearer tokens exist. Transfers use TLS only when deployed with HTTPS; make secure transport the supported production configuration and verify it. |
| B1c | **Out of core** | Project/folder permission granularity is premium. Core access remains at vault scope. |
| B2a | **Out of core** | Multiple project/library roots and per-root subset selection are excluded. Core uses one configured local vault. |
| B2b | **Partial** | Preview local/server differences before first sync to prevent surprising replacement or overwrite. This is core onboarding safety. |
| B3a | **Out of core** | Private draft history is a premium workflow. Core sharing follows lock → local edit → unlock and sync. |
| B3b | **Partial** | A persistent local pending-action queue retries offline work after restart. Add queued-upload version verification, explicit resume state, and permission/version rechecks before replay. |
| B3c | **Partial** | UI shows pending, syncing, synced, and error-like states. Define and expose the required Local only, Uploading, Server verified, and Failed states per captured version. |
| B4a | **Out of core** | Review of a complete multi-file set relative to a previously published set belongs to the premium change-set workflow. Core retains individual file history and sync. |
| B4b | **Out of core** | Atomic publication of related files as one named change set is a premium workflow. |
| B5a | **Out of core** | Recipient notification, staging, and difference preview before applying a published set are premium workflow. |
| B5b | **Out of core** | All-or-nothing safety checks across a staged multi-file update are part of premium set-based apply. Keep per-file conflict preservation in core. |
| B5c | **Out of core** | Durable multi-file staged apply with restart resume or rollback is part of premium set-based apply. |
| B6a | **Partial** | Preserve local and server versions when a stale lock, expired lease, or offline edit creates a per-file conflict. Publication-base validation for change sets is out of core. |
| B6b | **Partial** | Improve per-file conflict review with both authors, timestamps, and an explicit keep-local/keep-server choice. Shared-set conflict review is out of core. |
| B7a | **Partial** | Before replaying an offline queued edit, recheck current permission and server version; preserve and report a stale conflict. Private-draft replay is out of core. |
| B7b | **Partial** | Detect an unavailable configured vault and never interpret it as a mass deletion. Missing-library-drive coordination is out of core with multi-root support. |
| B8a | **Partial** | Basic daemon status, pending work, errors, and file states exist. A per-project activity dashboard and shared-set update state are extended workflows. |
| B8b | **Out of core** | A durable organization-wide activity audit covering share/apply/remove actions is an extended governance feature; core file history already records revisions. |

## C / Before live TRE use

| Ref | Status | Remaining work |
| --- | --- | --- |
| C1a | **Out of core** | Project/folder-scoped grants are premium. Core grants are No access, Viewer, or Editor at vault scope. |
| C1b | **Out of core** | Effective-access preview across project/folder inheritance is an extended administration workflow. |
| C1c | **Out of core** | Folder-scoped enforcement is premium. Core enforcement remains consistent at vault scope. |
| C2a | **Partial** | Revocation blocks future server access and closes change streams; queued uploads encounter server permission checks. Add explicit queue invalidation/status and test revocation during offline work. |
| C2b | **Built** | The permission dialog and operator usage guide explain that revocation blocks future server access but cannot remove downloaded local copies. |
| C3a | **Partial** | Checkpoints can now be pinned, and no file-version cleanup currently runs. Add explicit checkpoint-aware history retention rules if file-version cleanup is introduced. |
| C3b | **Partial** | Backup storage UI supports dry-run garbage collection; retention is configured as a snapshot count. Add a clear preview of backup snapshots/objects due for removal. |
| C3c | **Partial** | Incremental snapshots can be written to a separately mounted destination and include database/history state. Make independent storage an explicit production setup requirement and ensure all settings/configuration needed to rebuild are backed up. |
| C3d | **Partial** | UI exposes last successful backup and verification; CLI can restore a snapshot to a new directory. Document and perform a clean-server recovery, including permissions and settings. |
| C4a | **Out of core** | Dependency manifests for libraries and external files belong to premium project handoff. |
| C4b | **Out of core** | Agreed-set handoff/export to a clean workstation is a premium workflow. Core sync remains lock-based within the configured vault. |
| C5a | **Partial** | Install/startup and update documentation exists, and the desktop has an updater. Document tested reboot startup, rollback, and recovery procedures for supported TRE deployments. |
| C5b | **Out of core** | Ordinary project-file handoff export with a version list is out of core. Server backup recovery remains a core operating procedure (C3d). |
| C5c | **Partial** | Uninstall docs say local vault files remain usable. Verify this on supported Windows installation/removal paths; the Explorer extension is out of core. |

## D / Later SolidWorks work (optional for the first trial)

| Ref | Status | Remaining work |
| --- | --- | --- |
| D1 | **Out of core** | Read-only assembly reference audit: saved/resolved paths, configurations, missing references, duplicate names, external links, and unknown/unverified cases. |
| D2 | **Out of core** | Cross-indexed “where used” search over assemblies/drawings, with scan scope/date and rename impact preview. |
| D3 | **Out of core** | Named exact-version assembly checkpoint restore to an isolated folder with libraries, drawings, tables, and equations. |
| D4 | **Out of core** | Freeze reviewed PDF/STEP/DXF/BOM deliverables with revision and source-version list; provide shop read-only access. |

## Recommended completion order

### Gate A — Safe local capture and recovery

- [ ] Add a safe preflight scan/preview for a configured local vault and verify existing project bytes and paths stay unchanged at enrollment (A1b–A2a).
- [ ] Make exclusions visible/editable and define coverage for CAD, exports, and user-selected file types (A3a–A3c).
- [ ] Guarantee stable verified captures, retry/report failures, and reconcile cleanly after restart/backlog (A4a–A4b).
- [ ] Complete version-level metadata and safe in-place restore/replace flows (A5b–A6b); named checkpoints are implemented in web history (A5c).
- [ ] Improve deleted-file recovery (A7a). Basic daemon status and queued-work retry are already available; expanded tray controls are out of core (A8a–A8b).
- [ ] Run acceptance tests 01–04 and 11 from the feature requirements on disposable copies. Record build, evidence, and Pass/Fail/Pending separately; do not mark the gate complete from code review alone.

### Gate B — Reliable lock-based collaboration

- [x] Enforce lock → local edit → unlock/check-in in daemon and server; block unlocked check-ins, keep failed check-ins locked for retry, and require a lock for in-place restore.
- [ ] Validate supported LAN/remote deployment and require secure transport in production (B1a–B1b).
- [ ] Preview local/server differences before initial sync, and make queued offline uploads recheck current permission and server version before replay (B2b, B3b).
- [ ] Expose clear per-file Local, Uploading, Server verified, and Failed states; preserve and review stale per-file conflicts (B3c, B6a–B7b).
- [ ] Surface per-vault contact, pending uploads, conflicts, and sync errors (B8a). Organization-wide action audit is out of core (B8b).
- [ ] Run only acceptance scenarios that exercise lock → edit → unlock/sync, offline retry, and conflict recovery. Exclude private draft, multi-file publication, staged apply, and handoff scenarios.

### Gate C — Production controls and operating procedure

- [ ] Verify current No access / Viewer / Editor grants and enforcement at vault scope; folder/project scopes are out of core (C1a–C1c).
- [ ] Make revocation effects and surviving downloaded copies clear; verify queued offline uploads after revocation (C2a–C2b).
- [ ] Pin checkpoints, preview retention effects, and prove independent clean-server recovery with permissions/settings (C3a–C3d).
- [ ] Finish supported install/startup/update rollback/recovery and uninstall procedures (C5a, C5c); project handoff export is out of core (C5b).
- [ ] Run backup, permission, revocation, and uninstall acceptance scenarios with copies and independent backup media before live project use.

### Out of core / premium or extended workflows

- Private drafts and hidden pre-unlock uploads (B3a).
- Multi-file change-set review/publication and recipient-controlled staged apply (B4a–B5c).
- Multiple project/library roots (A1a, B2a); project/folder-scoped permissions (B1c, C1a–C1c); and dependency/handoff bundles (C4a–C4b).
- Separate-folder project export (A6a, C5b), folder deletion recovery/move review (A7a–A7b), advanced tray controls (A8a–A8b), and organization-wide activity audit (B8b).
- Windows Explorer shell integration and advanced SolidWorks workflows (A5a, D1–D4).
- Keep formal change orders, automatic part numbering, ERP integration, license billing, mobile apps, and automatic CAD reference rewriting out of the first release, as the requirements specify.

## Evidence reviewed

- Current Rust daemon watcher, state, commit, sync, and restore code under `crates/pdm-daemon/`.
- Desktop UI and Windows tray under `crates/pdm-ui/`; Windows Explorer scaffold under `crates/pdm-shell-win/`.
- Server API, access control, database, and backup code under `crates/pdm-server/`.
- User docs and admin web UI under `website/docs/` and `webui/src/`.
- The repository contains uncommitted desktop UI edits at review time; this checklist reflects the working tree as found and does not modify those edits.
