//! Scheduled backup/snapshot job (spec §Flow D).
//! Periodically snapshots the SQLite DB with SQLite's online backup API
//! (consistent under WAL and concurrent writers) plus manifests and blobs
//! into timestamped snapshot dirs, rotating old snapshots.

use anyhow::Result;
use std::path::{Path, PathBuf};

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    if !src.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Run one snapshot: consistent SQLite online backup + manifests + blobs.
pub fn run_snapshot(data_dir: &Path, db_path: &Path, dest_root: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dest_root)?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut snap = dest_root.join(format!("snapshot-{ts}"));
    let mut suffix = 1u32;
    while snap.exists() {
        snap = dest_root.join(format!("snapshot-{ts}-{suffix}"));
        suffix += 1;
    }
    std::fs::create_dir_all(&snap)?;

    if db_path.exists() {
        // Online backup reads committed pages through SQLite (including
        // un-checkpointed WAL frames), so it is safe while the server writes.
        let src = rusqlite::Connection::open(db_path)?;
        let mut dst = rusqlite::Connection::open(snap.join("pdm.db"))?;
        {
            let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
            backup.run_to_completion(128, std::time::Duration::from_millis(10), None)?;
        }
    }
    copy_dir_recursive(&data_dir.join("manifests"), &snap.join("manifests"))?;
    copy_dir_recursive(&data_dir.join("blobs"), &snap.join("blobs"))?;

    tracing::info!(path = %snap.display(), "backup snapshot complete");
    Ok(snap)
}

/// Delete oldest snapshots beyond `retain` count.
pub fn rotate(dest_root: &Path, retain: usize) -> Result<()> {
    if !dest_root.exists() {
        return Ok(());
    }
    let mut snaps: Vec<PathBuf> = std::fs::read_dir(dest_root)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("snapshot-"))
                .unwrap_or(false)
        })
        .collect();
    snaps.sort();
    while snaps.len() > retain {
        let old = snaps.remove(0);
        if let Err(e) = std::fs::remove_dir_all(&old) {
            tracing::warn!(path = %old.display(), "failed to remove old snapshot: {e}");
        } else {
            tracing::info!(path = %old.display(), "rotated out old snapshot");
        }
    }
    Ok(())
}

/// Spawn the periodic backup loop.
pub fn spawn_backup_loop(
    data_dir: PathBuf,
    db_path: PathBuf,
    dest: PathBuf,
    interval_minutes: u64,
    retain: usize,
) {
    let dest_for_log = dest.clone();
    tokio::spawn(async move {
        let mut ticker =
            tokio::time::interval(std::time::Duration::from_secs(interval_minutes * 60));
        ticker.tick().await; // skip immediate
        loop {
            ticker.tick().await;
            let dd = data_dir.clone();
            let dp = db_path.clone();
            let ds = dest.clone();
            let res = tokio::task::spawn_blocking(move || {
                run_snapshot(&dd, &dp, &ds).and_then(|_| rotate(&ds, retain))
            })
            .await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::error!("backup failed: {e:#}"),
                Err(e) => tracing::error!("backup task join failed: {e}"),
            }
        }
    });
    tracing::info!(dest = %dest_for_log.display(), interval_minutes, "backup job scheduled");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_copies_db_manifests_and_blobs() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let dest = tmp.path().join("backups");
        std::fs::create_dir_all(data.join("manifests")).unwrap();
        std::fs::create_dir_all(data.join("blobs/aa/bb")).unwrap();
        std::fs::write(data.join("manifests/hash.json"), b"{\"ok\":true}").unwrap();
        std::fs::write(data.join("blobs/aa/bb/chunk"), b"chunk-bytes").unwrap();

        let db_path = data.join("pdm.db");
        {
            // Leave a live WAL with an uncheckpointed row to prove the backup
            // uses SQLite's online API rather than copying the main file.
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE t (x INTEGER);
                 INSERT INTO t VALUES (42);",
            )
            .unwrap();
        }

        let snap = run_snapshot(&data, &db_path, &dest).unwrap();
        assert!(snap.starts_with(&dest));
        assert!(snap.join("pdm.db").exists());
        assert_eq!(
            std::fs::read(snap.join("manifests/hash.json")).unwrap(),
            b"{\"ok\":true}"
        );
        assert_eq!(
            std::fs::read(snap.join("blobs/aa/bb/chunk")).unwrap(),
            b"chunk-bytes"
        );
        let conn = rusqlite::Connection::open(snap.join("pdm.db")).unwrap();
        let x: i64 = conn.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(x, 42);

        // A second snapshot in the same second gets its own directory.
        let snap2 = run_snapshot(&data, &db_path, &dest).unwrap();
        assert_ne!(snap, snap2);
        assert!(snap2.exists());
    }

    #[test]
    fn rotate_keeps_newest_and_ignores_other_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path();
        for name in [
            "snapshot-100",
            "snapshot-200",
            "snapshot-300",
            "not-a-snapshot",
        ] {
            std::fs::create_dir_all(dest.join(name)).unwrap();
        }
        rotate(dest, 2).unwrap();
        assert!(!dest.join("snapshot-100").exists());
        assert!(dest.join("snapshot-200").exists());
        assert!(dest.join("snapshot-300").exists());
        assert!(dest.join("not-a-snapshot").exists());

        // Retaining more than exist is a no-op; missing root is fine.
        rotate(dest, 10).unwrap();
        assert!(dest.join("snapshot-200").exists());
        rotate(&tmp.path().join("missing"), 1).unwrap();
    }
}
