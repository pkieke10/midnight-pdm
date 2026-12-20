//! Local daemon SQLite state (spec §6.2) + small KV meta table.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Mutex;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS local_files (
    rel_path            TEXT PRIMARY KEY,
    synced_version      BIGINT NOT NULL DEFAULT 0,
    synced_manifest     TEXT,
    local_hash          TEXT,
    local_size          BIGINT,
    local_mtime_ns      BIGINT,
    sync_state          TEXT NOT NULL DEFAULT 'SYNCED',
    locked_by_user      TEXT,
    locked_by_device    TEXT,
    lock_expires_at     BIGINT,
    is_locked_by_me     INTEGER NOT NULL DEFAULT 0,
    last_error          TEXT
);

CREATE TABLE IF NOT EXISTS pending_actions (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    action_type         TEXT NOT NULL,
    rel_path            TEXT NOT NULL,
    payload_json        TEXT NOT NULL,
    retry_count         INTEGER NOT NULL DEFAULT 0,
    next_retry_at       BIGINT NOT NULL,
    created_at          BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS meta (
    key                 TEXT PRIMARY KEY,
    value               TEXT NOT NULL
);
"#;

#[derive(Debug, Clone, Default)]
pub struct LocalFile {
    pub rel_path: String,
    pub synced_version: i64,
    pub synced_manifest: Option<String>,
    pub local_hash: Option<String>,
    pub local_size: Option<i64>,
    pub local_mtime_ns: Option<i64>,
    pub sync_state: String,
    pub locked_by_user: Option<String>,
    pub locked_by_device: Option<String>,
    pub lock_expires_at: Option<i64>,
    pub is_locked_by_me: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // fields mirror pending_actions schema; some unused by retry loop
pub struct PendingAction {
    pub id: i64,
    pub action_type: String,
    pub rel_path: String,
    pub payload_json: String,
    pub retry_count: i64,
    pub next_retry_at: i64,
}

pub struct StateDb {
    conn: Mutex<Connection>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<LocalFile> {
    Ok(LocalFile {
        rel_path: r.get(0)?,
        synced_version: r.get(1)?,
        synced_manifest: r.get(2)?,
        local_hash: r.get(3)?,
        local_size: r.get(4)?,
        local_mtime_ns: r.get(5)?,
        sync_state: r.get(6)?,
        locked_by_user: r.get(7)?,
        locked_by_device: r.get(8)?,
        lock_expires_at: r.get(9)?,
        is_locked_by_me: r.get::<_, i64>(10)? != 0,
        last_error: r.get(11)?,
    })
}

const COLS: &str = "rel_path, synced_version, synced_manifest, local_hash, local_size, local_mtime_ns, sync_state, locked_by_user, locked_by_device, lock_expires_at, is_locked_by_me, last_error";

impl StateDb {
    // ---- vault-scoped tracking reset ----

    pub fn vault_marker(&self) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM meta WHERE key = 'vault_marker'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// If the configured vault changed, drop all per-vault tracking rows so
    /// files from a previous vault don't linger in `pdm-cli files` / status.
    /// Server-side locks/versions are unaffected; the initial scan re-syncs.
    pub fn reset_if_vault_changed(&self, marker: &str) -> Result<()> {
        if self.vault_marker()?.as_deref() == Some(marker) {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM local_files", [])?;
        conn.execute("DELETE FROM pending_actions", [])?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('vault_marker', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![marker],
        )?;
        Ok(())
    }

    pub fn open(path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert_local_file(&self, f: &LocalFile) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            &format!(
                "INSERT INTO local_files ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
                 ON CONFLICT(rel_path) DO UPDATE SET
                   synced_version=excluded.synced_version,
                   synced_manifest=excluded.synced_manifest,
                   local_hash=excluded.local_hash,
                   local_size=excluded.local_size,
                   local_mtime_ns=excluded.local_mtime_ns,
                   sync_state=excluded.sync_state,
                   locked_by_user=excluded.locked_by_user,
                   locked_by_device=excluded.locked_by_device,
                   lock_expires_at=excluded.lock_expires_at,
                   is_locked_by_me=excluded.is_locked_by_me,
                   last_error=excluded.last_error"
            ),
            params![
                f.rel_path,
                f.synced_version,
                f.synced_manifest,
                f.local_hash,
                f.local_size,
                f.local_mtime_ns,
                f.sync_state,
                f.locked_by_user,
                f.locked_by_device,
                f.lock_expires_at,
                f.is_locked_by_me as i64,
                f.last_error
            ],
        )?;
        Ok(())
    }

    /// Partial update: only sync bookkeeping fields. Upserts so files first
    /// seen via a commit (no prior watcher row) are still recorded.
    pub fn mark_synced(
        &self,
        rel_path: &str,
        version: i64,
        manifest: &str,
        local_hash: &str,
        size: i64,
        mtime_ns: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO local_files (rel_path, synced_version, synced_manifest, local_hash, local_size, local_mtime_ns, sync_state, last_error)
             VALUES (?1,?2,?3,?4,?5,?6,'SYNCED',NULL)
             ON CONFLICT(rel_path) DO UPDATE SET
               synced_version=excluded.synced_version,
               synced_manifest=excluded.synced_manifest,
               local_hash=excluded.local_hash,
               local_size=excluded.local_size,
               local_mtime_ns=excluded.local_mtime_ns,
               sync_state='SYNCED',
               last_error=NULL",
            params![rel_path, version, manifest, local_hash, size, mtime_ns],
        )?;
        Ok(())
    }

    pub fn set_sync_state(&self, rel_path: &str, state: &str, error: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO local_files (rel_path, sync_state, last_error) VALUES (?1,?2,?3)
             ON CONFLICT(rel_path) DO UPDATE SET sync_state=excluded.sync_state, last_error=excluded.last_error",
            params![rel_path, state, error],
        )?;
        Ok(())
    }

    pub fn set_local_modified(
        &self,
        rel_path: &str,
        hash: &str,
        size: i64,
        mtime_ns: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO local_files (rel_path, local_hash, local_size, local_mtime_ns, sync_state)
             VALUES (?1,?2,?3,?4,'LOCAL_MODIFIED')
             ON CONFLICT(rel_path) DO UPDATE SET
               local_hash=excluded.local_hash,
               local_size=excluded.local_size,
               local_mtime_ns=excluded.local_mtime_ns,
               sync_state='LOCAL_MODIFIED'",
            params![rel_path, hash, size, mtime_ns],
        )?;
        Ok(())
    }

    /// After an in-place historical restore, keep the server's current head as
    /// the merge parent and represent the restored bytes as a local edit.
    pub fn mark_restore_pending(
        &self,
        rel_path: &str,
        base_version: i64,
        base_manifest: Option<&str>,
        local_hash: &str,
        size: i64,
        mtime_ns: i64,
        changed: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO local_files (rel_path, synced_version, synced_manifest, local_hash, local_size, local_mtime_ns, sync_state, last_error)
             VALUES (?1,?2,?3,?4,?5,?6,?7,NULL)
             ON CONFLICT(rel_path) DO UPDATE SET
               synced_version=excluded.synced_version,
               synced_manifest=excluded.synced_manifest,
               local_hash=excluded.local_hash,
               local_size=excluded.local_size,
               local_mtime_ns=excluded.local_mtime_ns,
               sync_state=excluded.sync_state,
               last_error=NULL",
            params![
                rel_path,
                base_version,
                base_manifest,
                local_hash,
                size,
                mtime_ns,
                if changed { "LOCAL_MODIFIED" } else { "SYNCED" }
            ],
        )?;
        Ok(())
    }

    pub fn get_file(&self, rel_path: &str) -> Result<Option<LocalFile>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {COLS} FROM local_files WHERE rel_path=?1"),
            params![rel_path],
            map_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_files(&self) -> Result<Vec<LocalFile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare(&format!("SELECT {COLS} FROM local_files ORDER BY rel_path"))?;
        let rows = stmt
            .query_map([], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drop all per-vault tracking (used by Reset & Pull).
    pub fn wipe_local_files(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM local_files", [])?;
        conn.execute("DELETE FROM pending_actions", [])?;
        Ok(())
    }

    pub fn delete_file_row(&self, rel_path: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM local_files WHERE rel_path=?1",
            params![rel_path],
        )?;
        Ok(())
    }

    pub fn set_lock_state(
        &self,
        rel_path: &str,
        locked_by_user: Option<&str>,
        locked_by_device: Option<&str>,
        expires_at: Option<i64>,
        is_locked_by_me: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO local_files (rel_path, locked_by_user, locked_by_device, lock_expires_at, is_locked_by_me)
             VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(rel_path) DO UPDATE SET
               locked_by_user=excluded.locked_by_user,
               locked_by_device=excluded.locked_by_device,
               lock_expires_at=excluded.lock_expires_at,
               is_locked_by_me=excluded.is_locked_by_me",
            params![rel_path, locked_by_user, locked_by_device, expires_at, is_locked_by_me as i64],
        )?;
        Ok(())
    }

    // ---- pending actions ----

    #[cfg(test)]
    pub fn enqueue(
        &self,
        action_type: &str,
        rel_path: &str,
        payload: &str,
        next_retry_at: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO pending_actions (action_type, rel_path, payload_json, next_retry_at, created_at) VALUES (?1,?2,?3,?4,?5)",
            params![action_type, rel_path, payload, next_retry_at, now()],
        )?;
        Ok(())
    }

    pub fn due_actions(&self, now_ts: i64) -> Result<Vec<PendingAction>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, action_type, rel_path, payload_json, retry_count, next_retry_at FROM pending_actions WHERE next_retry_at <= ?1 ORDER BY id LIMIT 50",
        )?;
        let rows = stmt
            .query_map(params![now_ts], |r| {
                Ok(PendingAction {
                    id: r.get(0)?,
                    action_type: r.get(1)?,
                    rel_path: r.get(2)?,
                    payload_json: r.get(3)?,
                    retry_count: r.get(4)?,
                    next_retry_at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn remove_action(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM pending_actions WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn bump_action(&self, id: i64, retry_count: i64, next_retry_at: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE pending_actions SET retry_count=?2, next_retry_at=?3 WHERE id=?1",
            params![id, retry_count, next_retry_at],
        )?;
        Ok(())
    }

    pub fn pending_count(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT COUNT(*) FROM pending_actions", [], |r| r.get(0))?)
    }

    // ---- meta kv ----

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT value FROM meta WHERE key=?1", params![key], |r| {
            r.get(0)
        })
        .optional()
        .map_err(Into::into)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, StateDb) {
        let tmp = tempfile::tempdir().unwrap();
        let db = StateDb::open(&tmp.path().join("state.db")).unwrap();
        (tmp, db)
    }

    fn file(path: &str) -> LocalFile {
        LocalFile {
            rel_path: path.into(),
            synced_version: 1,
            synced_manifest: Some("mh".into()),
            local_hash: Some("h".into()),
            local_size: Some(10),
            local_mtime_ns: Some(5),
            sync_state: "SYNCED".into(),
            ..Default::default()
        }
    }

    #[test]
    fn upsert_get_list() {
        let (_t, db) = db();
        db.upsert_local_file(&file("a.txt")).unwrap();
        db.upsert_local_file(&file("dir/b.txt")).unwrap();
        assert_eq!(db.list_files().unwrap().len(), 2);
        assert!(db.get_file("a.txt").unwrap().is_some());
        assert!(db.get_file("nope").unwrap().is_none());
        db.delete_file_row("a.txt").unwrap();
        assert_eq!(db.list_files().unwrap().len(), 1);
    }

    #[test]
    fn mark_synced_and_states() {
        let (_t, db) = db();
        db.upsert_local_file(&file("a.txt")).unwrap();
        db.mark_synced("a.txt", 3, "mhash", "lh", 42, 99).unwrap();
        let f = db.get_file("a.txt").unwrap().unwrap();
        assert_eq!(f.synced_version, 3);
        assert_eq!(f.synced_manifest.as_deref(), Some("mhash"));
        assert_eq!(f.local_size, Some(42));
        db.set_local_modified("a.txt", "h2", 50, 100).unwrap();
        db.set_sync_state("a.txt", "CONFLICT", Some("boom"))
            .unwrap();
        let f = db.get_file("a.txt").unwrap().unwrap();
        assert_eq!(f.sync_state, "CONFLICT");
        assert_eq!(f.last_error.as_deref(), Some("boom"));
    }

    #[test]
    fn vault_change_wipes_tracking() {
        let (_t, db) = db();
        db.reset_if_vault_changed("vaultA|main").unwrap();
        db.upsert_local_file(&file("a.txt")).unwrap();
        db.enqueue("commit", "a.txt", "{}", 0).unwrap();
        assert_eq!(db.list_files().unwrap().len(), 1);
        assert_eq!(db.pending_count().unwrap(), 1);
        // same marker -> no wipe
        db.reset_if_vault_changed("vaultA|main").unwrap();
        assert_eq!(db.list_files().unwrap().len(), 1);
        // different vault -> wipe
        db.reset_if_vault_changed("vaultB|eng").unwrap();
        assert!(db.list_files().unwrap().is_empty());
        assert_eq!(db.pending_count().unwrap(), 0);
        assert_eq!(db.vault_marker().unwrap().as_deref(), Some("vaultB|eng"));
    }

    #[test]
    fn pending_action_lifecycle() {
        let (_t, db) = db();
        db.enqueue("commit", "x.txt", "{}", 100).unwrap();
        db.enqueue("commit", "y.txt", "{}", 0).unwrap();
        // only y.txt is due now
        let due = db.due_actions(50).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].rel_path, "y.txt");
        let due = db.due_actions(200).unwrap();
        assert_eq!(due.len(), 2);
        // bump x.txt's retry out past now
        let x = due.iter().find(|a| a.rel_path == "x.txt").unwrap();
        db.bump_action(x.id, 1, 1000).unwrap();
        let due = db.due_actions(150).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].rel_path, "y.txt");
        db.remove_action(x.id).unwrap();
        assert_eq!(db.pending_count().unwrap(), 1);
    }

    #[test]
    fn meta_kv() {
        let (_t, db) = db();
        assert!(db.meta_get("k").unwrap().is_none());
        db.meta_set("k", "v").unwrap();
        assert_eq!(db.meta_get("k").unwrap().as_deref(), Some("v"));
        db.meta_set("k", "v2").unwrap();
        assert_eq!(db.meta_get("k").unwrap().as_deref(), Some("v2"));
    }
}
