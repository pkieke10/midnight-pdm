use super::{Db, Vault};
use crate::blobs::ManifestStore;
use anyhow::{Context, Result};
use pdm_core::manifest::Manifest;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum VaultRole {
    Viewer,
    Editor,
}

impl VaultRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct VaultGrant {
    pub vault_id: String,
    pub role: String,
    pub can_delete: bool,
}

pub(crate) struct VaultAccess {
    pub vault_id: String,
    pub write: bool,
    pub delete: bool,
}

pub(super) fn migrate_memberships(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let first_run = tx.execute(
        "INSERT OR IGNORE INTO permission_migrations VALUES ('vault_memberships')",
        [],
    )? == 1;
    if first_run {
        tx.execute(
            "INSERT INTO vault_memberships (vault_id, user_id, role, can_delete)
             SELECT v.id, u.id, CASE u.role WHEN 'member' THEN 'editor' ELSE 'viewer' END,
                    u.role='member'
             FROM vaults v CROSS JOIN users u WHERE u.role IN ('member','readonly')",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

impl Db {
    pub(crate) fn vaults_for_user(&self, user_id: &str) -> Result<Vec<Vault>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT v.id, v.name FROM vaults v JOIN users u ON u.id=?1
             LEFT JOIN vault_memberships m ON m.vault_id=v.id AND m.user_id=u.id
             WHERE u.role='admin' OR m.user_id IS NOT NULL ORDER BY v.name",
        )?;
        let vaults = stmt
            .query_map([user_id], |r| {
                Ok(Vault {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(vaults)
    }

    pub(crate) fn vault_access(&self, user_id: &str, vault: &str) -> Result<Option<VaultAccess>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT v.id,
                    u.role='admin' OR (u.role='member' AND m.role='editor'),
                    u.role='admin' OR (u.role='member' AND m.role='editor' AND m.can_delete)
             FROM vaults v JOIN users u ON u.id=?1
             LEFT JOIN vault_memberships m ON m.vault_id=v.id AND m.user_id=u.id
             WHERE v.id=(SELECT id FROM vaults WHERE id=?2 OR name=?2 ORDER BY id=?2 DESC LIMIT 1)
               AND (u.role='admin' OR m.user_id IS NOT NULL)",
                params![user_id, vault],
                |r| {
                    Ok(VaultAccess {
                        vault_id: r.get(0)?,
                        write: r.get(1)?,
                        delete: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn can_write_any_vault(&self, user_id: &str) -> Result<bool> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM users u WHERE u.id=?1 AND
               (u.role='admin' OR (u.role='member' AND EXISTS(
                  SELECT 1 FROM vault_memberships m WHERE m.user_id=u.id AND m.role='editor'))))",
            [user_id],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn account_role(&self, user_id: &str) -> Result<Option<String>> {
        let conn = self.conn();
        Ok(conn
            .query_row("SELECT role FROM users WHERE id=?1", [user_id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub(crate) fn set_member_account_role(&self, user_id: &str, role: &str) -> Result<bool> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let updated = tx.execute(
            "UPDATE users SET role=?2 WHERE id=?1 AND role IN ('member','readonly')",
            params![user_id, role],
        )? == 1;
        if updated && role == "readonly" {
            tx.execute(
                "UPDATE vault_memberships SET role='viewer', can_delete=0 WHERE user_id=?1",
                [user_id],
            )?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub(crate) fn list_vault_grants(&self, user_id: &str) -> Result<Vec<VaultGrant>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT m.vault_id, CASE WHEN u.role='readonly' THEN 'viewer' ELSE m.role END,
                    u.role='member' AND m.role='editor' AND m.can_delete
             FROM vault_memberships m JOIN users u ON u.id=m.user_id
             WHERE m.user_id=?1 ORDER BY m.vault_id",
        )?;
        let grants = stmt
            .query_map([user_id], |r| {
                Ok(VaultGrant {
                    vault_id: r.get(0)?,
                    role: r.get(1)?,
                    can_delete: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(grants)
    }

    pub(crate) fn set_vault_grant(
        &self,
        user_id: &str,
        vault_id: &str,
        role: VaultRole,
        can_delete: bool,
    ) -> Result<bool> {
        let conn = self.conn();
        let changed = conn.execute(
            "INSERT INTO vault_memberships (vault_id, user_id, role, can_delete)
             SELECT ?2, id, ?3, ?4 FROM users WHERE id=?1 AND
               (role='member' OR (role='readonly' AND ?3='viewer'))
             ON CONFLICT(vault_id,user_id) DO UPDATE SET role=excluded.role, can_delete=excluded.can_delete",
            params![user_id, vault_id, role.as_str(), can_delete],
        )? == 1;
        Ok(changed)
    }

    pub(crate) fn remove_vault_grant(&self, user_id: &str, vault_id: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM vault_memberships WHERE user_id=?1 AND vault_id=?2",
            params![user_id, vault_id],
        )?;
        Ok(())
    }

    /// Index all retained versions, including versions of deleted files.
    /// Record completion in the same transaction so startup can safely retry.
    pub fn migrate_vault_chunks(&self, manifests: &ManifestStore) -> Result<()> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let first_run = tx.execute(
            "INSERT OR IGNORE INTO permission_migrations VALUES ('vault_chunks')",
            [],
        )? == 1;
        if first_run {
            let mut stmt =
                tx.prepare("SELECT DISTINCT vault_id, manifest_hash FROM file_versions")?;
            let mut rows = stmt.query([])?;
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO vault_chunks (vault_id, chunk_hash)
                 SELECT ?1, chunk_hash FROM chunks WHERE chunk_hash=?2",
            )?;
            while let Some(row) = rows.next()? {
                let vault: String = row.get(0)?;
                let hash: String = row.get(1)?;
                let bytes = match manifests.get(&hash) {
                    Ok(bytes) => bytes,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        tracing::warn!(manifest = %hash, "Skipping unavailable historical manifest during vault chunk migration");
                        continue;
                    }
                    Err(error) => {
                        return Err(error)
                            .context("reading historical manifest for vault permissions")
                    }
                };
                let manifest: Manifest = serde_json::from_slice(&bytes)
                    .with_context(|| format!("indexing historical manifest {hash}"))?;
                for chunk in manifest.chunks {
                    insert.execute(params![vault, chunk.hash])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn link_vault_chunks(
        conn: &Connection,
        vault: &str,
        hashes: &[String],
    ) -> Result<()> {
        let mut insert = conn.prepare_cached(
            "INSERT OR IGNORE INTO vault_chunks (vault_id, chunk_hash) VALUES (?1, ?2)",
        )?;
        for hash in hashes {
            insert.execute(params![vault, hash])?;
        }
        Ok(())
    }

    pub(crate) fn stage_chunk(&self, user: &str, hash: &str) -> Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO staged_chunks (user_id, chunk_hash) VALUES (?1, ?2)",
            params![user, hash],
        )?;
        Ok(())
    }

    pub(crate) fn can_read_chunk(
        &self,
        user: &str,
        vault: Option<&str>,
        hash: &str,
    ) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM vault_chunks c JOIN vault_memberships m ON m.vault_id=c.vault_id
                WHERE c.chunk_hash=?1 AND m.user_id=?2 AND (?3 IS NULL OR c.vault_id=?3)
            )",
        )?;
        Ok(stmt.query_row(params![hash, user, vault], |r| r.get(0))?)
    }

    pub(crate) fn missing_chunks_for_writer(
        &self,
        user: &str,
        vault: Option<&str>,
        hashes: &[String],
    ) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM staged_chunks s WHERE s.chunk_hash=?1 AND s.user_id=?2)
              OR EXISTS (SELECT 1 FROM vault_chunks c JOIN vault_memberships m ON m.vault_id=c.vault_id
                         WHERE c.chunk_hash=?1 AND m.user_id=?2 AND (?3 IS NULL OR c.vault_id=?3))",
        )?;
        let mut missing = Vec::new();
        for hash in hashes {
            if !stmt.query_row(params![hash, user, vault], |r| r.get::<_, bool>(0))? {
                missing.push(hash.clone());
            }
        }
        Ok(missing)
    }
}
