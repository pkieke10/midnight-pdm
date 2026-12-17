//! Scheduled backup/snapshot job (spec §Flow D).
//! Periodically copies the SQLite DB (after WAL checkpoint) plus manifests
//! and blobs into timestamped snapshot dirs, rotating old snapshots.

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

/// Run one snapshot: checkpoint DB, copy db + manifests + blobs to dest.
pub fn run_snapshot(data_dir: &Path, db_path: &Path, dest_root: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dest_root)?;

    // Checkpoint WAL so the .db file is consistent.
    {
        let conn = rusqlite::Connection::open(db_path)?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let snap = dest_root.join(format!("snapshot-{ts}"));
    std::fs::create_dir_all(&snap)?;

    if db_path.exists() {
        std::fs::copy(db_path, snap.join("pdm.db"))?;
        // also copy WAL/SHM if present for completeness
        for ext in ["wal", "shm"] {
            let p = db_path.with_extension(ext);
            if p.exists() {
                std::fs::copy(&p, snap.join(format!("pdm.db.{ext}")))?;
            }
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
