---
title: Using Midnight PDM
description: Daily workflow, file states, locking, CLI & GUI reference
---

## Daily workflow

1. Lock the file before opening it for changes. A tracked file is read-only
   while it is unlocked or locked by another device.
2. Edit and save the local file while you hold the lock. The daemon records
   the pending local change but does not publish it to teammates yet.
3. Choose **Unlock & Sync** to upload and verify the new version, then release
   the lock. If check-in fails, the daemon keeps the lock and local edit so
   you can retry without losing work.
4. Or use `pdm-ui` for a dashboard of every file's state, `pdm-cli` for
   scripting, or the **web UI** at `http://<server>:8443/ui`.

## File states

| State | Icon | Meaning |
|---|---|---|
| `SYNCED` | ✓ | Local file matches latest server version |
| `LOCAL_MODIFIED` | ● | Local edits waiting for Unlock & Sync |
| `SYNCING` | ↻ | Upload/download in progress |
| `CONFLICT` | ⚠ | Remote change collided — your copy preserved as `name.conflict-<user>-<ts>.<ext>` |
| `LOCKED_OTHER` | 🔒 | Someone else holds the lock; local file is read-only |
| `ERROR` | ✗ | Last sync failed — see `last_error` |

## Locking semantics

- Server-side **leases** with TTL (default 2h) refreshed by daemon
  heartbeats — crashed workstations never wedge files.
- Locking makes *your* tracked copy writable. Unlocked or conflicting tracked
  files stay read-only (`chmod a-w` / `FILE_ATTRIBUTE_READONLY`).
- `auto_lock_extensions` in `client.toml` auto-checks-out newly created files
  with matching extensions (e.g. `.sldprt`, `.sldasm`). Existing files are
  not auto-locked on edit or unlock; use Lock when you want to check one out.

## Desktop app (`pdm-ui`, Slint)

- **Header:** daemon status, vault path, pending offline actions, and
  **Sync Now / Check for Updates / Setup** buttons.
- **File table:** files are grouped into collapsible folders. Click a file to
  select it; Shift-click another file to select the inclusive range between
  them. Per-row **lock / unlock / hist** buttons still act on one file.
- **Bottom bar:** Lock selected and Unlock & Sync act on every selected file;
  History is enabled for one selected file. **Refresh** and **Reset & Pull**
  are also available.
- **Refresh** reconciles disk vs. tracked state and pulls server changes.
  Local edits still need a lock and Unlock & Sync before check-in.
- **Reset & Pull** deletes all local vault files and re-downloads the full
  server state (use Refresh first; Reset loses uncommitted local work).
- History dialog offers per-version **Restore** while the file is locked.

## Web UI (`/ui`)

React app embedded in `pdm-server`: Vaults, Files (search/sort, download any
version, text preview, history), Locks (incl. admin force-unlock), Users
(admin create + one-time tokens), Account (password & session tokens).
Live-updates over SSE.

## Vault permissions

In the self-hosted web UI, an administrator can open **Users → Edit
permissions** from a non-admin user's action menu. Select a vault and choose
**No access**, **Viewer**, or **Editor**, then save the grant.

| Vault role | Access |
|---|---|
| No access | The vault is hidden from discovery and inaccessible through the file and sync APIs. |
| Viewer | Browse files and history, download versions, and sync changes down. |
| Editor | Viewer access plus version commits and file locks. Direct deletion is an additional grant. |

New non-admin accounts and new vaults require explicit assignments. Existing
server administrators retain access to every vault. On upgrade, existing
members get Editor access with direct deletion on their existing vaults.
Existing read-only users get Viewer access. Changing a member's account role
to Read only converts their Editor grants to Viewer and removes direct deletion.

Revoking an account or vault grant blocks future server access and sync. It
cannot remove files already downloaded to a workstation; administrators must
handle any surviving local copies through their organization's device and
data-handling process. The permissions dialog shows this limit before access
is changed.

Scripts can list grants with `GET /api/v1/admin/users/{user_id}/vaults`.
Use `PUT /api/v1/admin/users/{user_id}/vaults/{vault_id}` with
`{"role":"editor","can_delete":false}` to set a grant and `DELETE` on the same
path to revoke it. For non-admin accounts, use
`PUT /api/v1/admin/users/{user_id}/role` with `{"role":"readonly"}` or
`{"role":"member"}` to change the account role.

## Shared file deletion requests

Admins and Editors with direct deletion permission can delete shared files
directly. Viewers and other Editors can request deletion. To request deletion,
open a file's action menu in the web UI or select a synced file in the desktop
inspector and choose **Request deletion**. Use **Files → Deletion requests**
in the web UI to track requests. Admins can approve or reject requests there.

For scripts, use the self-hosted API with an authenticated bearer token and
a vault-relative path.

| Action | API request |
|---|---|
| Request deletion | `POST /api/v1/files/deletion-requests` with `{"vault_id":"main","path":"Parts/Bracket.step"}` |
| Check requests | `GET /api/v1/files/deletion-requests?vault_id=main`. Admins see all requests for the vault. Other users see their own. |
| Review a request | An admin sends `POST /api/v1/files/deletion-requests/{id}` with `{"approve":true}` to approve or `{"approve":false}` to reject. |

Approval deletes the shared file and retains its version history. If a newer
version is committed while the request is pending, approval returns HTTP 409
and the requester can submit a new request for the current version.

## CLI reference

```bash
pdm-cli status                     # daemon + connection status
pdm-cli files                      # all tracked files & states
pdm-cli lock <path> [<path>...]    # check out (vault-relative paths)
pdm-cli unlock <path> [...]        # check in; commits dirty files first
pdm-cli unlock --no-commit <path>  # release lock without committing
pdm-cli force-unlock <path>        # admin: break someone else's lock
pdm-cli sync [paths...]            # pull/reconcile; check in edits with unlock
pdm-cli history <path>             # version list
pdm-cli restore <path> <version>   # restore into a locked working copy
pdm-cli socket                     # print the local IPC socket path
```

Paths are **vault-relative** with forward slashes, e.g.
`Assemblies/Chassis/UpperArm.sldasm`.

## Ignored files

Never synced: `~$*`, `*.tmp`, `*.swp`, `*.bak`, `*.orig`, `*~`, `.pdm/**`,
`*.pdm-tmp*`, `.git/**`, `.svn/**`, `target/**`, `node_modules/**`,
`.DS_Store`, `Thumbs.db`, `desktop.ini`. Extend via `ignore_patterns` in
`client.toml`.

## Version history & restore

Every commit is an immutable, content-addressed snapshot. History is visible
in `pdm-ui`, `pdm-cli history`, and the web UI; restore writes the chosen
version into the locked working copy. Unlock & Sync checks the restored bytes
in as a new head — history is never rewritten.

In web history, choose **Checkpoint** beside an exact version to save a
shared named recovery point with an optional note. Pin a checkpoint to mark
the version as retained; pinned checkpoints must be unpinned before removal.
Checkpoints identify an existing version and do not copy file data. File
version cleanup is not currently provided, so pinning records retention intent
for future cleanup policy rather than changing today's history retention.
