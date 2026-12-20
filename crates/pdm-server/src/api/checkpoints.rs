//! Named recovery points attached to immutable file versions.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use pdm_core::path::RelPath;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{err, not_found, readable_vault, writable_vault, AppState, AuthUser};

#[derive(Deserialize)]
pub(super) struct CheckpointQuery {
    vault_id: String,
    path: String,
}

#[derive(Deserialize)]
pub(super) struct CreateCheckpoint {
    vault_id: String,
    path: String,
    version: i64,
    name: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
pub(super) struct PinCheckpoint {
    vault_id: String,
    pinned: bool,
}

#[derive(Serialize)]
pub(super) struct CheckpointDto {
    id: String,
    vault_id: String,
    rel_path: String,
    version: i64,
    name: String,
    note: String,
    created_by: String,
    created_at: i64,
    is_pinned: bool,
}

impl From<crate::db::CheckpointRow> for CheckpointDto {
    fn from(row: crate::db::CheckpointRow) -> Self {
        Self {
            id: row.id,
            vault_id: row.vault_id,
            rel_path: row.rel_path,
            version: row.version,
            name: row.name,
            note: row.note,
            created_by: row.created_by,
            created_at: row.created_at,
            is_pinned: row.is_pinned,
        }
    }
}

pub(super) async fn list(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<CheckpointQuery>,
) -> Result<Json<Vec<CheckpointDto>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let path = RelPath::new(&q.path).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let rows = state
        .db
        .list_checkpoints(&vault_id, path.as_str())
        .map_err(err)?;
    Ok(Json(rows.into_iter().map(CheckpointDto::from).collect()))
}

pub(super) async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateCheckpoint>,
) -> Result<(StatusCode, Json<CheckpointDto>), (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &req.vault_id)?;
    let path = RelPath::new(&req.path).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let name = req.name.trim();
    let note = req.note.trim();
    if name.is_empty() || name.len() > 120 {
        return Err((
            StatusCode::BAD_REQUEST,
            "checkpoint name must be 1-120 characters".into(),
        ));
    }
    if note.len() > 2000 {
        return Err((
            StatusCode::BAD_REQUEST,
            "checkpoint note must be at most 2000 characters".into(),
        ));
    }
    if req.version <= 0
        || state
            .db
            .get_version(&vault_id, path.as_str(), req.version)
            .map_err(err)?
            .is_none()
    {
        return Err(not_found("file version not found"));
    }
    let row = state
        .db
        .create_checkpoint(
            &Uuid::new_v4().to_string(),
            &vault_id,
            path.as_str(),
            req.version,
            name,
            note,
            &auth.0.id,
        )
        .map_err(err)?;
    Ok((StatusCode::CREATED, Json(CheckpointDto::from(row))))
}

pub(super) async fn pin(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PinCheckpoint>,
) -> Result<StatusCode, (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &req.vault_id)?;
    if !state
        .db
        .set_checkpoint_pinned(&id, &vault_id, req.pinned)
        .map_err(err)?
    {
        return Err(not_found("checkpoint not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn delete(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<VaultQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &q.vault_id)?;
    match state.db.delete_checkpoint(&id, &vault_id).map_err(err)? {
        Some(false) => Ok(StatusCode::NO_CONTENT),
        Some(true) => Err((
            StatusCode::CONFLICT,
            "unpin checkpoint before deleting it".into(),
        )),
        None => Err(not_found("checkpoint not found")),
    }
}

#[derive(Deserialize)]
pub(super) struct VaultQuery {
    vault_id: String,
}
