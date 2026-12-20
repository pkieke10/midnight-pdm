//! SQLite metadata store (spec §6.1). WAL mode, single-writer Mutex.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Mutex;

pub(crate) mod deletion_requests;
pub(crate) mod permissions;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id              TEXT PRIMARY KEY,
    username        TEXT NOT NULL UNIQUE,
    token_hash      TEXT NOT NULL,
    password_hash   TEXT,
    role            TEXT NOT NULL DEFAULT 'member',
    created_at      BIGINT NOT NULL
);

-- Web-UI login sessions: short-lived bearer tokens issued after password auth.
CREATE TABLE IF NOT EXISTS sessions (
    token_hash      TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL REFERENCES users(id),
    created_at      BIGINT NOT NULL,
    expires_at      BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS vaults (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    created_at      BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS files (
    vault_id            TEXT NOT NULL REFERENCES vaults(id),
    rel_path            TEXT NOT NULL,
    latest_version      BIGINT NOT NULL DEFAULT 0,
    latest_manifest     TEXT,
    is_deleted          INTEGER NOT NULL DEFAULT 0,
    updated_at          BIGINT NOT NULL,
    PRIMARY KEY (vault_id, rel_path)
);

CREATE TABLE IF NOT EXISTS file_versions (
    vault_id            TEXT NOT NULL,
    rel_path            TEXT NOT NULL,
    version             BIGINT NOT NULL,
    manifest_hash       TEXT NOT NULL,
    file_size           BIGINT NOT NULL,
    file_hash           TEXT NOT NULL,
    author_user_id      TEXT NOT NULL,
    device_id           TEXT NOT NULL,
    comment             TEXT NOT NULL DEFAULT '',
    created_at          BIGINT NOT NULL,
    PRIMARY KEY (vault_id, rel_path, version),
    FOREIGN KEY (vault_id, rel_path) REFERENCES files(vault_id, rel_path)
);

CREATE TABLE IF NOT EXISTS locks (
    vault_id            TEXT NOT NULL,
    rel_path            TEXT NOT NULL,
    owner_user_id       TEXT NOT NULL,
    owner_username      TEXT NOT NULL,
    owner_device_id     TEXT NOT NULL,
    acquired_at         BIGINT NOT NULL,
    heartbeat_at        BIGINT NOT NULL,
    expires_at          BIGINT NOT NULL,
    PRIMARY KEY (vault_id, rel_path)
);

CREATE TABLE IF NOT EXISTS chunks (
    chunk_hash          TEXT PRIMARY KEY,
    raw_size            INTEGER NOT NULL,
    stored_size         INTEGER NOT NULL,
    codec               TEXT NOT NULL,
    storage_key         TEXT NOT NULL,
    created_at          BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS permission_migrations (
    name TEXT PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS vault_memberships (
    vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('viewer', 'editor')),
    can_delete INTEGER NOT NULL DEFAULT 0 CHECK (can_delete IN (0, 1)),
    PRIMARY KEY (vault_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_vault_memberships_user ON vault_memberships(user_id);

CREATE TABLE IF NOT EXISTS vault_chunks (
    vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    chunk_hash TEXT NOT NULL REFERENCES chunks(chunk_hash) ON DELETE CASCADE,
    PRIMARY KEY (vault_id, chunk_hash)
);
CREATE INDEX IF NOT EXISTS idx_vault_chunks_hash ON vault_chunks(chunk_hash);

CREATE TABLE IF NOT EXISTS staged_chunks (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    chunk_hash TEXT NOT NULL REFERENCES chunks(chunk_hash) ON DELETE CASCADE,
    PRIMARY KEY (user_id, chunk_hash)
);

CREATE TABLE IF NOT EXISTS change_log (
    seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
    vault_id            TEXT NOT NULL,
    rel_path            TEXT NOT NULL,
    event_type          TEXT NOT NULL,
    payload_json        TEXT NOT NULL,
    created_at          BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS deletion_requests (
    id                  TEXT PRIMARY KEY,
    vault_id            TEXT NOT NULL REFERENCES vaults(id),
    rel_path            TEXT NOT NULL,
    version             INTEGER NOT NULL,
    requested_by        TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    status              TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected')),
    decided_by          TEXT,
    decided_at          INTEGER,
    reason              TEXT
);

CREATE TABLE IF NOT EXISTS checkpoints (
    id                  TEXT PRIMARY KEY,
    vault_id            TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    rel_path            TEXT NOT NULL,
    version             BIGINT NOT NULL,
    name                TEXT NOT NULL,
    note                TEXT NOT NULL DEFAULT '',
    created_by          TEXT NOT NULL REFERENCES users(id),
    created_at          BIGINT NOT NULL,
    is_pinned           INTEGER NOT NULL DEFAULT 0 CHECK (is_pinned IN (0, 1)),
    FOREIGN KEY (vault_id, rel_path, version) REFERENCES file_versions(vault_id, rel_path, version)
);
CREATE INDEX IF NOT EXISTS idx_checkpoints_vault_path ON checkpoints(vault_id, rel_path, created_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_pending_deletion_request
    ON deletion_requests(vault_id, rel_path, version, requested_by) WHERE status='pending';
CREATE INDEX IF NOT EXISTS idx_change_log_vault_seq ON change_log(vault_id, seq);
CREATE INDEX IF NOT EXISTS idx_files_vault ON files(vault_id, is_deleted);
"#;

#[derive(Debug, Clone)]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: String,
}

#[derive(Debug, Clone)]
pub struct Vault {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct FileRow {
    pub rel_path: String,
    pub latest_version: i64,
    pub latest_manifest: Option<String>,
    pub is_deleted: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct VersionRow {
    pub version: i64,
    pub manifest_hash: String,
    pub file_size: i64,
    pub file_hash: String,
    pub author_user_id: String,
    pub device_id: String,
    pub comment: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct CheckpointRow {
    pub id: String,
    pub vault_id: String,
    pub rel_path: String,
    pub version: i64,
    pub name: String,
    pub note: String,
    pub created_by: String,
    pub created_at: i64,
    pub is_pinned: bool,
}

#[derive(Debug, Clone)]
pub struct LockRow {
    pub rel_path: String,
    pub owner_user_id: String,
    pub owner_username: String,
    pub owner_device_id: String,
    pub acquired_at: i64,
    pub heartbeat_at: i64,
    pub expires_at: i64,
}

impl LockRow {
    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at <= now
    }
}

#[derive(Debug, Clone)]
pub struct ChunkRow {
    pub chunk_hash: String,
    pub raw_size: i64,
    pub stored_size: i64,
    pub codec: String,
    pub storage_key: String,
}

#[derive(Debug, Clone)]
pub struct ChangeRow {
    pub seq: i64,
    pub vault_id: String,
    pub rel_path: String,
    pub event_type: String,
    pub payload_json: String,
    pub created_at: i64,
}

/// Outcome of a lock acquisition attempt.
pub enum AcquireOutcome {
    Granted(LockRow),
    Conflict(LockRow),
}

pub struct Db {
    conn: Mutex<Connection>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Db {
    /// Lock the single SQLite connection. A poisoned mutex only means a
    /// previous holder panicked between statements; SQLite rolled that
    /// transaction back, so recovering the guard is safe.
    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Open (and migrate) the SQLite database at `path`.
    pub fn open(path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening sqlite at {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        // Migration: add password_hash to pre-existing users tables.
        let has_pw: bool = conn
            .prepare("PRAGMA table_info(users)")?
            .query_map([], |r| r.get::<_, String>(1))?
            .any(|c| c.map(|n| n == "password_hash").unwrap_or(false));
        if !has_pw {
            conn.execute_batch("ALTER TABLE users ADD COLUMN password_hash TEXT;")?;
        }
        let has_reason = conn
            .prepare("PRAGMA table_info(deletion_requests)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|column| column.is_ok_and(|name| name == "reason"));
        if !has_reason {
            conn.execute("ALTER TABLE deletion_requests ADD COLUMN reason TEXT", [])?;
        }
        permissions::migrate_memberships(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ---- users ----

    pub fn create_user(
        &self,
        id: &str,
        username: &str,
        token_hash: &str,
        role: &str,
        password_hash: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO users (id, username, token_hash, password_hash, role, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![id, username, token_hash, password_hash, role, now()],
        )?;
        Ok(())
    }

    pub fn password_hash_for(&self, username: &str) -> Result<Option<String>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT password_hash FROM users WHERE username = ?1",
            params![username],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map(|o| o.flatten())
        .map_err(Into::into)
    }

    pub fn set_password_hash(&self, username: &str, hash: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "UPDATE users SET password_hash = ?2 WHERE username = ?1",
            params![username, hash],
        )?;
        Ok(())
    }

    // ---- sessions (web UI password login) ----

    pub fn create_session(&self, token_hash: &str, user_id: &str, ttl_secs: i64) -> Result<()> {
        let conn = self.conn();
        let now = now();
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?1,?2,?3,?4)",
            params![token_hash, user_id, now, now + ttl_secs],
        )?;
        // opportunistic cleanup of expired sessions
        conn.execute("DELETE FROM sessions WHERE expires_at < ?1", params![now])?;
        Ok(())
    }

    /// Resolve a session token to its user; expired sessions are rejected.
    pub fn user_by_session(&self, token_hash: &str) -> Result<Option<User>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT u.id, u.username, u.role FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2",
            params![token_hash, now()],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    role: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn user_by_token(&self, token_hash: &str) -> Result<Option<User>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, username, role FROM users WHERE token_hash = ?1",
            params![token_hash],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    role: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn user_by_name(&self, username: &str) -> Result<Option<User>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, username, role FROM users WHERE username = ?1",
            params![username],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    role: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id, username, role FROM users ORDER BY username")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    role: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn user_count(&self) -> Result<i64> {
        let conn = self.conn();
        Ok(conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)
    }

    pub fn delete_user(&self, username: &str) -> Result<()> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE username=?1)",
            [username],
        )?;
        tx.execute("DELETE FROM users WHERE username=?1", [username])?;
        tx.commit()?;
        Ok(())
    }

    // ---- vaults ----

    pub fn create_vault(&self, id: &str, name: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO vaults (id, name, created_at) VALUES (?1,?2,?3)",
            params![id, name, now()],
        )?;
        Ok(())
    }

    pub fn get_vault(&self, id: &str) -> Result<Option<Vault>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id, name FROM vaults WHERE id = ?1 OR name = ?1 ORDER BY id=?1 DESC LIMIT 1",
            params![id],
            |r| {
                Ok(Vault {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_vaults(&self) -> Result<Vec<Vault>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id, name FROM vaults ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Vault {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ---- files / versions ----

    pub fn get_file(&self, vault_id: &str, rel_path: &str) -> Result<Option<FileRow>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT rel_path, latest_version, latest_manifest, is_deleted, updated_at FROM files WHERE vault_id=?1 AND rel_path=?2",
            params![vault_id, rel_path],
            |r| Ok(FileRow {
                rel_path: r.get(0)?,
                latest_version: r.get(1)?,
                latest_manifest: r.get(2)?,
                is_deleted: r.get::<_, i64>(3)? != 0,
                updated_at: r.get(4)?,
            }),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_files(&self, vault_id: &str, include_deleted: bool) -> Result<Vec<FileRow>> {
        let conn = self.conn();
        let sql = if include_deleted {
            "SELECT rel_path, latest_version, latest_manifest, is_deleted, updated_at FROM files WHERE vault_id=?1"
        } else {
            "SELECT rel_path, latest_version, latest_manifest, is_deleted, updated_at FROM files WHERE vault_id=?1 AND is_deleted=0"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map(params![vault_id], |r| {
                Ok(FileRow {
                    rel_path: r.get(0)?,
                    latest_version: r.get(1)?,
                    latest_manifest: r.get(2)?,
                    is_deleted: r.get::<_, i64>(3)? != 0,
                    updated_at: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Atomically record a new file version. Returns the assigned version number.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_version(
        &self,
        vault_id: &str,
        rel_path: &str,
        manifest_hash: &str,
        file_size: i64,
        file_hash: &str,
        author_user_id: &str,
        device_id: &str,
        comment: &str,
        event_payload: &str,
    ) -> Result<i64> {
        self.commit_version_with_chunks(
            vault_id,
            rel_path,
            manifest_hash,
            file_size,
            file_hash,
            author_user_id,
            device_id,
            comment,
            event_payload,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_version_with_chunks(
        &self,
        vault_id: &str,
        rel_path: &str,
        manifest_hash: &str,
        file_size: i64,
        file_hash: &str,
        author_user_id: &str,
        device_id: &str,
        comment: &str,
        event_payload: &str,
        chunks: &[String],
    ) -> Result<i64> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        Self::link_vault_chunks(&tx, vault_id, chunks)?;

        let (version, parent_manifest): (i64, Option<String>) = tx
            .query_row(
                "SELECT latest_version, latest_manifest FROM files WHERE vault_id=?1 AND rel_path=?2",
                params![vault_id, rel_path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, None));
        let new_version = version + 1;

        tx.execute(
            "INSERT INTO files (vault_id, rel_path, latest_version, latest_manifest, is_deleted, updated_at)
             VALUES (?1,?2,?3,?4,0,?5)
             ON CONFLICT(vault_id, rel_path) DO UPDATE SET
               latest_version=excluded.latest_version,
               latest_manifest=excluded.latest_manifest,
               is_deleted=0,
               updated_at=excluded.updated_at",
            params![vault_id, rel_path, new_version, manifest_hash, now()],
        )?;

        tx.execute(
            "INSERT INTO file_versions (vault_id, rel_path, version, manifest_hash, file_size, file_hash, author_user_id, device_id, comment, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![vault_id, rel_path, new_version, manifest_hash, file_size, file_hash, author_user_id, device_id, comment, now()],
        )?;

        // Keep parent linkage discoverable via change payload.
        let mut payload: serde_json::Value =
            serde_json::from_str(event_payload).unwrap_or(serde_json::json!({}));
        if let serde_json::Value::Object(ref mut m) = payload {
            m.insert(
                "parent_manifest_hash".into(),
                serde_json::json!(parent_manifest.unwrap_or_default()),
            );
            m.insert("version".into(), serde_json::json!(new_version));
        }
        tx.execute(
            "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'UPSERT_VERSION',?3,?4)",
            params![vault_id, rel_path, payload.to_string(), now()],
        )?;

        tx.commit()?;
        Ok(new_version)
    }

    pub fn mark_deleted(&self, vault_id: &str, rel_path: &str) -> Result<()> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        Self::record_delete(&tx, vault_id, rel_path)?;
        tx.commit()?;
        Ok(())
    }

    fn record_delete(conn: &Connection, vault_id: &str, rel_path: &str) -> Result<()> {
        conn.execute(
            "INSERT INTO files (vault_id, rel_path, latest_version, latest_manifest, is_deleted, updated_at)
             VALUES (?1,?2,0,NULL,1,?3)
             ON CONFLICT(vault_id, rel_path) DO UPDATE SET is_deleted=1, updated_at=excluded.updated_at",
            params![vault_id, rel_path, now()],
        )?;
        conn.execute(
            "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'DELETE','{}',?3)",
            params![vault_id, rel_path, now()],
        )?;
        Ok(())
    }

    pub fn file_versions(&self, vault_id: &str, rel_path: &str) -> Result<Vec<VersionRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT version, manifest_hash, file_size, file_hash, author_user_id, device_id, comment, created_at
             FROM file_versions WHERE vault_id=?1 AND rel_path=?2 ORDER BY version DESC",
        )?;
        let rows = stmt
            .query_map(params![vault_id, rel_path], |r| {
                Ok(VersionRow {
                    version: r.get(0)?,
                    manifest_hash: r.get(1)?,
                    file_size: r.get(2)?,
                    file_hash: r.get(3)?,
                    author_user_id: r.get(4)?,
                    device_id: r.get(5)?,
                    comment: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_version(
        &self,
        vault_id: &str,
        rel_path: &str,
        version: i64,
    ) -> Result<Option<VersionRow>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT version, manifest_hash, file_size, file_hash, author_user_id, device_id, comment, created_at
             FROM file_versions WHERE vault_id=?1 AND rel_path=?2 AND version=?3",
            params![vault_id, rel_path, version],
            |r| Ok(VersionRow {
                version: r.get(0)?,
                manifest_hash: r.get(1)?,
                file_size: r.get(2)?,
                file_hash: r.get(3)?,
                author_user_id: r.get(4)?,
                device_id: r.get(5)?,
                comment: r.get(6)?,
                created_at: r.get(7)?,
            }),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn create_checkpoint(
        &self,
        id: &str,
        vault_id: &str,
        rel_path: &str,
        version: i64,
        name: &str,
        note: &str,
        created_by: &str,
    ) -> Result<CheckpointRow> {
        let conn = self.conn();
        let created_at = now();
        conn.execute(
            "INSERT INTO checkpoints (id, vault_id, rel_path, version, name, note, created_by, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, vault_id, rel_path, version, name, note, created_by, created_at],
        )?;
        Ok(CheckpointRow {
            id: id.to_string(),
            vault_id: vault_id.to_string(),
            rel_path: rel_path.to_string(),
            version,
            name: name.to_string(),
            note: note.to_string(),
            created_by: created_by.to_string(),
            created_at,
            is_pinned: false,
        })
    }

    pub fn list_checkpoints(&self, vault_id: &str, rel_path: &str) -> Result<Vec<CheckpointRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, vault_id, rel_path, version, name, note, created_by, created_at, is_pinned
             FROM checkpoints WHERE vault_id=?1 AND rel_path=?2 ORDER BY created_at DESC, id",
        )?;
        let rows = stmt
            .query_map(params![vault_id, rel_path], checkpoint_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Update pin state, constrained to the checkpoint's vault. Returns false
    /// when the checkpoint does not exist in that vault.
    pub fn set_checkpoint_pinned(&self, id: &str, vault_id: &str, pinned: bool) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE checkpoints SET is_pinned=?3 WHERE id=?1 AND vault_id=?2",
            params![id, vault_id, pinned],
        )?;
        Ok(changed == 1)
    }

    /// Pinned checkpoints must be explicitly unpinned before removal.
    pub fn delete_checkpoint(&self, id: &str, vault_id: &str) -> Result<Option<bool>> {
        let conn = self.conn();
        let pinned = conn
            .query_row(
                "SELECT is_pinned FROM checkpoints WHERE id=?1 AND vault_id=?2",
                params![id, vault_id],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if pinned == Some(false) {
            conn.execute(
                "DELETE FROM checkpoints WHERE id=?1 AND vault_id=?2",
                params![id, vault_id],
            )?;
        }
        Ok(pinned)
    }

    // ---- locks ----

    /// Check that the caller still holds an unexpired lock for this exact
    /// vault, path, account, and device. Manifest commits use this as the
    /// server-side check-in gate.
    pub fn owns_active_lock(
        &self,
        vault_id: &str,
        rel_path: &str,
        user_id: &str,
        device_id: &str,
    ) -> Result<bool> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM locks WHERE vault_id=?1 AND rel_path=?2
                AND owner_user_id=?3 AND owner_device_id=?4 AND expires_at>?5)",
            params![vault_id, rel_path, user_id, device_id, now()],
            |row| row.get(0),
        )?)
    }

    /// Try to acquire a lock. `now`-expired locks are treated as free.
    /// Same owner re-acquiring refreshes the lease.
    pub fn acquire_lock(
        &self,
        vault_id: &str,
        rel_path: &str,
        user_id: &str,
        username: &str,
        device_id: &str,
        ttl_secs: i64,
    ) -> Result<AcquireOutcome> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let now = now();

        let existing = tx
            .query_row(
                "SELECT rel_path, owner_user_id, owner_username, owner_device_id, acquired_at, heartbeat_at, expires_at
                 FROM locks WHERE vault_id=?1 AND rel_path=?2",
                params![vault_id, rel_path],
                |r| {
                    Ok(LockRow {
                        rel_path: r.get(0)?,
                        owner_user_id: r.get(1)?,
                        owner_username: r.get(2)?,
                        owner_device_id: r.get(3)?,
                        acquired_at: r.get(4)?,
                        heartbeat_at: r.get(5)?,
                        expires_at: r.get(6)?,
                    })
                },
            )
            .optional()?;

        if let Some(lock) = existing {
            if !lock.is_expired(now) {
                if lock.owner_user_id == user_id && lock.owner_device_id == device_id {
                    // refresh lease
                    let new_exp = now + ttl_secs;
                    tx.execute(
                        "UPDATE locks SET heartbeat_at=?1, expires_at=?2 WHERE vault_id=?3 AND rel_path=?4",
                        params![now, new_exp, vault_id, rel_path],
                    )?;
                    let refreshed = LockRow {
                        heartbeat_at: now,
                        expires_at: new_exp,
                        ..lock
                    };
                    tx.execute(
                        "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'LOCK_ACQUIRED',?3,?4)",
                        params![vault_id, rel_path, serde_json::json!({"owner": username, "expires_at": new_exp}).to_string(), now],
                    )?;
                    tx.commit()?;
                    return Ok(AcquireOutcome::Granted(refreshed));
                }
                // conflict; still log nothing
                tx.commit()?;
                return Ok(AcquireOutcome::Conflict(lock));
            }
            // expired -> fall through and take over
        }

        let expires = now + ttl_secs;
        tx.execute(
            "INSERT INTO locks (vault_id, rel_path, owner_user_id, owner_username, owner_device_id, acquired_at, heartbeat_at, expires_at)
             VALUES (?1,?2,?3,?4,?5,?6,?6,?7)
             ON CONFLICT(vault_id, rel_path) DO UPDATE SET
               owner_user_id=excluded.owner_user_id,
               owner_username=excluded.owner_username,
               owner_device_id=excluded.owner_device_id,
               acquired_at=excluded.acquired_at,
               heartbeat_at=excluded.heartbeat_at,
               expires_at=excluded.expires_at",
            params![vault_id, rel_path, user_id, username, device_id, now, expires],
        )?;
        tx.execute(
            "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'LOCK_ACQUIRED',?3,?4)",
            params![vault_id, rel_path, serde_json::json!({"owner": username, "expires_at": expires}).to_string(), now],
        )?;
        tx.commit()?;
        Ok(AcquireOutcome::Granted(LockRow {
            rel_path: rel_path.to_string(),
            owner_user_id: user_id.to_string(),
            owner_username: username.to_string(),
            owner_device_id: device_id.to_string(),
            acquired_at: now,
            heartbeat_at: now,
            expires_at: expires,
        }))
    }

    /// Release locks owned by `user_id` on the given paths.
    /// Returns paths actually released.
    pub fn release_locks(
        &self,
        vault_id: &str,
        paths: &[String],
        user_id: &str,
        device_id: &str,
    ) -> Result<Vec<String>> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let mut released = Vec::new();
        for p in paths {
            let n = tx.execute(
                "DELETE FROM locks WHERE vault_id=?1 AND rel_path=?2 AND owner_user_id=?3 AND owner_device_id=?4",
                params![vault_id, p, user_id, device_id],
            )?;
            if n > 0 {
                released.push(p.clone());
                tx.execute(
                    "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'LOCK_RELEASED','{}',?3)",
                    params![vault_id, p, now()],
                )?;
            }
        }
        tx.commit()?;
        Ok(released)
    }

    /// Force-release a lock regardless of owner (admin). Returns true if a lock existed.
    pub fn force_release(&self, vault_id: &str, rel_path: &str) -> Result<bool> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let n = tx.execute(
            "DELETE FROM locks WHERE vault_id=?1 AND rel_path=?2",
            params![vault_id, rel_path],
        )?;
        if n > 0 {
            tx.execute(
                "INSERT INTO change_log (vault_id, rel_path, event_type, payload_json, created_at) VALUES (?1,?2,'LOCK_RELEASED',?3,?4)",
                params![vault_id, rel_path, serde_json::json!({"forced": true}).to_string(), now()],
            )?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Heartbeat: extend leases for paths locked by this user/device.
    pub fn heartbeat(
        &self,
        vault_id: &str,
        paths: &[String],
        user_id: &str,
        device_id: &str,
        ttl_secs: i64,
    ) -> Result<usize> {
        let conn = self.conn();
        let now = now();
        let new_exp = now + ttl_secs;
        let mut n = 0;
        for p in paths {
            n += conn.execute(
                "UPDATE locks SET heartbeat_at=?1, expires_at=?2 WHERE vault_id=?3 AND rel_path=?4 AND owner_user_id=?5 AND owner_device_id=?6",
                params![now, new_exp, vault_id, p, user_id, device_id],
            )?;
        }
        Ok(n)
    }

    pub fn get_locks(&self, vault_id: &str, paths: Option<&[String]>) -> Result<Vec<LockRow>> {
        let conn = self.conn();
        let now = now();
        if let Some(ps) = paths {
            if !ps.is_empty() {
                let placeholders = ps.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                let sql = format!(
                    "SELECT rel_path, owner_user_id, owner_username, owner_device_id, acquired_at, heartbeat_at, expires_at
                     FROM locks WHERE vault_id=?1 AND expires_at > ?2 AND rel_path IN ({placeholders})"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut params_vec: Vec<&dyn rusqlite::types::ToSql> = vec![&vault_id, &now];
                for p in ps {
                    params_vec.push(p);
                }
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(params_vec), lock_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                return Ok(rows);
            }
        }
        let mut stmt = conn.prepare(
            "SELECT rel_path, owner_user_id, owner_username, owner_device_id, acquired_at, heartbeat_at, expires_at
             FROM locks WHERE vault_id=?1 AND expires_at > ?2",
        )?;
        let rows = stmt
            .query_map(params![vault_id, now], lock_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Remove all expired locks and sessions; returns count removed.
    pub fn sweep_expired(&self) -> Result<usize> {
        let conn = self.conn();
        let n = conn.execute("DELETE FROM locks WHERE expires_at <= ?1", params![now()])?;
        conn.execute(
            "DELETE FROM sessions WHERE expires_at <= ?1",
            params![now()],
        )?;
        Ok(n)
    }

    // ---- chunks ----

    pub fn chunk_exists(&self, hash: &str) -> Result<bool> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT 1 FROM chunks WHERE chunk_hash=?1",
                params![hash],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn missing_chunks(&self, hashes: &[String]) -> Result<Vec<String>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let mut out = Vec::new();
        // chunked IN queries to stay under SQLITE_MAX_VARIABLE_NUMBER
        for chunk in hashes.chunks(500) {
            let placeholders = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let sql = format!("SELECT chunk_hash FROM chunks WHERE chunk_hash IN ({placeholders})");
            let mut stmt = conn.prepare(&sql)?;
            let present: std::collections::HashSet<String> = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter()), |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for h in chunk {
                if !present.contains(h) {
                    out.push(h.clone());
                }
            }
        }
        Ok(out)
    }

    pub fn put_chunk(
        &self,
        hash: &str,
        raw_size: i64,
        stored_size: i64,
        codec: &str,
        storage_key: &str,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT OR IGNORE INTO chunks (chunk_hash, raw_size, stored_size, codec, storage_key, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![hash, raw_size, stored_size, codec, storage_key, now()],
        )?;
        Ok(())
    }

    pub fn get_chunk(&self, hash: &str) -> Result<Option<ChunkRow>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT chunk_hash, raw_size, stored_size, codec, storage_key FROM chunks WHERE chunk_hash=?1",
            params![hash],
            |r| Ok(ChunkRow {
                chunk_hash: r.get(0)?,
                raw_size: r.get(1)?,
                stored_size: r.get(2)?,
                codec: r.get(3)?,
                storage_key: r.get(4)?,
            }),
        )
        .optional()
        .map_err(Into::into)
    }

    // ---- change log ----

    pub fn changes_since(
        &self,
        vault_id: &str,
        since_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChangeRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT seq, vault_id, rel_path, event_type, payload_json, created_at
             FROM change_log WHERE vault_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![vault_id, since_seq, limit], |r| {
                Ok(ChangeRow {
                    seq: r.get(0)?,
                    vault_id: r.get(1)?,
                    rel_path: r.get(2)?,
                    event_type: r.get(3)?,
                    payload_json: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn latest_seq(&self, vault_id: &str) -> Result<i64> {
        let conn = self.conn();
        let seq = conn.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM change_log WHERE vault_id=?1",
            params![vault_id],
            |r| r.get(0),
        )?;
        Ok(seq)
    }
}

fn lock_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<LockRow> {
    Ok(LockRow {
        rel_path: r.get(0)?,
        owner_user_id: r.get(1)?,
        owner_username: r.get(2)?,
        owner_device_id: r.get(3)?,
        acquired_at: r.get(4)?,
        heartbeat_at: r.get(5)?,
        expires_at: r.get(6)?,
    })
}

fn checkpoint_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CheckpointRow> {
    Ok(CheckpointRow {
        id: r.get(0)?,
        vault_id: r.get(1)?,
        rel_path: r.get(2)?,
        version: r.get(3)?,
        name: r.get(4)?,
        note: r.get(5)?,
        created_by: r.get(6)?,
        created_at: r.get(7)?,
        is_pinned: r.get(8)?,
    })
}
