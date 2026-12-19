---
title: Storage and backups
description: Configure incremental snapshots, verify and restore data, and monitor disk usage
---

## Configure the server

Use a dedicated destination for one Midnight PDM installation. For protection against disk failure, mount an independent drive or volume at the destination and grant the server service account read and write access. Configure the mount to be available before the server starts. A separate directory or Docker named volume can still share the primary disk. Midnight accepts a missing destination and creates it on the next backup, so check the mount before starting a backup when using removable media.

```toml
[storage]
backend = "local"
warning_percent = 80
critical_percent = 90

[backup]
enabled = true
interval_minutes = 60
destination_dir = "/mnt/backups/pdm"
retain_snapshots = 168
gc_grace_hours = 24
```

The scheduled job first runs one interval after server startup. Disabling scheduling still allows manual operations when a destination is configured. Retention counts incremental snapshots only and runs after a successful creation. Capacity thresholds apply to the primary and backup filesystems and only affect administrator warnings.

Use a filesystem with reliable file locking and atomic rename. The server and CLI must see the same destination and lock file. Keep the backup destination outside the primary data, database, and blob paths. Restrict access to the backup files as you would to the production database.

## What a snapshot contains

```text
destination_dir/
  .pdm-backup.lock
  backup-repository/
    FORMAT
    blobs/<aa>/<bb>/<chunk-hash>
    manifests/<manifest-hash>.json
    snapshots/<snapshot-id>/
      pdm.db
      snapshot.json
      COMPLETE
  snapshot-1700000000/    # an existing full-copy backup, if present
```

SQLite's online backup API captures committed rows, including WAL transactions, through a separate connection. A WAL read transaction pins the database view until the SQLite copy finishes. The server publishes chunks before inserting their database rows and writes manifests before committing file revisions. Once the SQLite copy is complete, the backup resolves its references and releases the live database connection before copying objects. New uploads and revisions can continue during this work. A commit is represented according to whether its database transaction was visible at the captured point.

The shared repository holds independent copies of each registered chunk, including staged chunks known to SQLite, and each manifest for a retained revision, including revisions of deleted files. It preserves the live chunk codec. New objects are checked as they are copied. On subsequent runs, reused chunks are checked for presence and encoded length, and reused manifests are checked by digest and parsed. A full verification reads and hashes all referenced chunks, including reused ones.

Each snapshot contains a full, standalone SQLite database and small metadata with timestamps, format version, a database checksum, and object counts and transfer sizes. The database and manifests provide the reference list. A snapshot becomes visible after its completion marker and metadata have been written and the staging directory is renamed. Create, verify, restore, retention, and garbage collection coordinate through a repository file lock. A failed run can leave unreferenced objects and staged files that subsequent maintenance can clean up.

For an unchanged dataset, 168 snapshots share one set of immutable objects. If the encoded chunks and manifests total 10 GB, that set needs about 10 GB plus filesystem overhead. Allow extra space for each SQLite copy, metadata, temporary files, objects awaiting garbage collection, and any legacy backup directories. The reproducible storage check is `cargo test -p pdm-server retains_168_unchanged_snapshots_with_one_copy_of_immutable_content`. It uses a small multi-chunk fixture and measures the repository contents after 168 runs.

## Create, list, and verify

Run maintenance commands with the server's configuration and storage permissions. Commands work while the server is running, subject to the repository lock. Back up and verify a snapshot before your first recovery drill.

```bash
pdm-server --config /etc/pdm/server.toml backup create
pdm-server --config /etc/pdm/server.toml backup list
pdm-server --config /etc/pdm/server.toml backup verify <snapshot-id>
```

The admin console at `/ui#/storage` supports immediate backups, verification, and dry-run garbage collection. Verification checks database integrity, manifest digests and references, and the decoded size and BLAKE3 digest of each chunk. A missing object or a failed digest check makes verification fail. Failed checks are visible in the snapshot table. A successful creation alone does not detect same-size damage to a reused chunk. Schedule periodic verification of important snapshots and keep an additional independent copy when you need protection from repository corruption.

## Restore to a new directory

```bash
pdm-server --config /etc/pdm/server.toml backup restore <snapshot-id> \
  --destination /srv/pdm-recovery
```

Choose a path that does not exist, outside the configured primary and backup storage trees. The command stages the data next to that path, verifies it, and publishes the new directory. It restores `pdm.db`, `blobs/`, and `manifests/`, including users, vault memberships, file history, and lease rows. Lease and session expiry still follow the server clock.

To bring the recovery online, stop the production service, keep its old data available, and point `server.data_dir`, `database.sqlite_path`, and `storage.local_blobs_dir` at the restored layout. Give the service account access to the recovered files. Start an isolated instance first to check sign-in, vault permissions, and historical downloads. Coordinate client reconnects if their local revisions are newer than the recovered point.

Back up the server configuration, certificates, and other deployment files separately. Snapshots capture server-side data through a point in time. Workstation saves that had yet to commit and data committed after that point may need separate recovery. Checksums detect damage and do not provide encryption or authentication against someone who can rewrite the repository.

## Retention and garbage collection

Snapshot rotation removes old incremental database snapshots after a successful creation. Shared objects remain until a garbage collection pass establishes that no retained snapshot references them. Deleting a file in a vault preserves its earlier revisions and their chunks.

```bash
pdm-server --config /etc/pdm/server.toml backup gc --dry-run
pdm-server --config /etc/pdm/server.toml backup gc --apply
```

The first apply pass records newly observed unreferenced objects. A later apply pass can delete them once `gc_grace_hours` has elapsed and all retained snapshots still leave them unreferenced. Dry runs report what a pass would find without starting the grace clock. Apply passes are CLI-only. Garbage collection checks the retained metadata, database integrity digests, and object references before deleting anything. A missing or damaged retained database or manifest, or a missing or incorrectly sized retained chunk, blocks reclamation. A filesystem change outside the tool can invalidate these guarantees, so keep the repository under the server's exclusive management.

## Upgrade from full-copy backups

Leave existing `snapshot-<unix-seconds>[-<sequence>]` directories where they are. New incremental backups go into `backup-repository/` alongside them, and `backup list`, `backup verify`, and `backup restore` accept legacy IDs. Legacy verification checks the database and available data without modifying the old copy. Legacy snapshots did not have completion markers, so treat an entry as a recovery candidate until it verifies. The legacy implementation also missed chunks for some custom blob paths. Verification identifies those incomplete backups.

After retaining and testing the recovery points you need, archive legacy directories elsewhere or delete selected legacy directories manually. Confirm the exact paths and keep any recovery points that predate the new repository. Retention and garbage collection leave the legacy directories alone.

## How storage metrics are calculated

The server refreshes inventory about once a minute and after completed maintenance jobs. The page displays the sample timestamp and lets administrators request a refresh. Inventory uses one background scan at a time. Files written while a scan runs can briefly appear missing or unindexed. Run verification to check a snapshot's integrity.

| Metric | Calculation |
|---|---|
| Filesystem capacity and available | Filesystem-reported total bytes and bytes available to the server account. Warnings use the fraction of total bytes unavailable to that account. Distinct primary and backup volumes are probed separately. |
| Primary storage | SQLite and its live sidecars, files under the manifest store, and files under the chunk store. File lengths describe data on disk and exclude filesystem allocation and allocation metadata. |
| SQLite and sidecars | Database, WAL, shared-memory, and rollback journal lengths where present. |
| Physical chunk storage and count | One on-disk file per valid chunk key across the server, including unindexed chunks. The inventory compares actual lengths with SQLite `stored_size` and reports missing objects, unexpected lengths, and temporary or other files. |
| Current logical size and file count | Latest revision sizes and number of current, non-deleted files. |
| Retained revision size and count | Sizes and count of all retained revisions, including current versions and versions of deleted files. |
| Deduplication savings | Retained logical revision bytes minus SQLite `raw_size` summed once per unique chunk referenced by retained revisions across all vaults. |
| Compression savings | SQLite `raw_size` minus `stored_size` for that same distinct referenced set. Encodings that expand data can produce negative savings. |
| Per-vault referenced and history-only chunks | Actual stored lengths of unique chunks associated with the vault in `vault_chunks`. History-only bytes count the subset absent from the vault's current file manifests. A shared chunk counts once in each vault that references it, so vault totals can exceed the global chunk total. |
| Last vault modification | Latest file modification or deletion recorded in that vault. |
| Backup repository size | Lengths of all files under `backup-repository/`, including database snapshots, shared objects, grace-period objects and temporary files. Legacy full-copy directories still consume filesystem space and are outside this metric. |
| Backup copied, reused, and estimated savings | Copied and reused count only immutable object bytes for a snapshot. Estimated savings compare the immutable bytes that would be required by separate copies of the retained incremental snapshots with actual shared object bytes in the repository. Database copies are displayed separately. |

All storage and backup API routes require an administrator. The read routes are `GET /api/v1/admin/storage`, `GET /api/v1/admin/storage/vaults`, and `GET /api/v1/admin/backups`. Storage refresh uses `POST /api/v1/admin/storage/refresh`. Backup actions use `POST /api/v1/admin/backups/create`, `POST /api/v1/admin/backups/{id}/verify`, and `POST /api/v1/admin/backups/gc/dry-run`. Accepted actions run in the background and the backup inventory reports the current and most recent operation.
