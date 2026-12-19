use super::{now, Db};
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;

const COLUMNS: &str =
    "id, vault_id, rel_path, version, requested_by, created_at, status, decided_by, decided_at, reason";

#[derive(Serialize)]
pub(crate) struct DeletionRequest {
    id: String,
    vault_id: String,
    rel_path: String,
    version: i64,
    requested_by: String,
    created_at: i64,
    status: String,
    decided_by: Option<String>,
    decided_at: Option<i64>,
    reason: Option<String>,
}

impl DeletionRequest {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            vault_id: row.get(1)?,
            rel_path: row.get(2)?,
            version: row.get(3)?,
            requested_by: row.get(4)?,
            created_at: row.get(5)?,
            status: row.get(6)?,
            decided_by: row.get(7)?,
            decided_at: row.get(8)?,
            reason: row.get(9)?,
        })
    }
}

pub(crate) enum DeletionDecision {
    Approved(String),
    Rejected,
    NotFound,
    AlreadyDecided,
    FileChanged,
}

impl Db {
    pub(crate) fn request_deletion(
        &self,
        vault_id: &str,
        path: &str,
        user_id: &str,
        reason: Option<&str>,
    ) -> Result<Option<DeletionRequest>> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO deletion_requests (id, vault_id, rel_path, version, requested_by, created_at, reason)
             SELECT ?1, vault_id, rel_path, latest_version, ?4, ?5, ?6 FROM files
             WHERE vault_id=?2 AND rel_path=?3 AND is_deleted=0
             ON CONFLICT (vault_id, rel_path, version, requested_by) WHERE status='pending' DO NOTHING",
            params![id, vault_id, path, user_id, now(), reason],
        )?;
        let request = tx
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM deletion_requests
                     WHERE vault_id=?1 AND rel_path=?2 AND requested_by=?3 AND status='pending'
                       AND version=(SELECT latest_version FROM files WHERE vault_id=?1 AND rel_path=?2 AND is_deleted=0)"
                ),
                params![vault_id, path, user_id],
                DeletionRequest::from_row,
            )
            .optional()?;
        tx.commit()?;
        Ok(request)
    }

    pub(crate) fn list_deletion_requests(
        &self,
        vault_id: &str,
        requester: Option<&str>,
    ) -> Result<Vec<DeletionRequest>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM deletion_requests
             WHERE vault_id=?1 AND (?2 IS NULL OR requested_by=?2)
             ORDER BY created_at DESC, id"
        ))?;
        let rows = stmt
            .query_map(params![vault_id, requester], DeletionRequest::from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub(crate) fn decide_deletion(
        &self,
        id: &str,
        reviewer: &str,
        approve: bool,
    ) -> Result<DeletionDecision> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let request = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM deletion_requests WHERE id=?1"),
                [id],
                DeletionRequest::from_row,
            )
            .optional()?;
        let Some(request) = request else {
            return Ok(DeletionDecision::NotFound);
        };
        if request.status != "pending" {
            return Ok(DeletionDecision::AlreadyDecided);
        }
        if approve {
            let version = tx
                .query_row(
                    "SELECT latest_version FROM files WHERE vault_id=?1 AND rel_path=?2 AND is_deleted=0",
                    params![request.vault_id, request.rel_path],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?;
            if version != Some(request.version) {
                return Ok(DeletionDecision::FileChanged);
            }
            Self::record_delete(&tx, &request.vault_id, &request.rel_path)?;
        }
        tx.execute(
            "UPDATE deletion_requests SET status=?2, decided_by=?3, decided_at=?4 WHERE id=?1",
            params![
                id,
                if approve { "approved" } else { "rejected" },
                reviewer,
                now()
            ],
        )?;
        tx.commit()?;
        Ok(if approve {
            DeletionDecision::Approved(request.vault_id)
        } else {
            DeletionDecision::Rejected
        })
    }
}
