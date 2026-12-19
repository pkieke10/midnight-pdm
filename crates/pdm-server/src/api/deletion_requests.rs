use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use pdm_core::path::RelPath;
use serde::Deserialize;

use super::{err, is_admin, not_found, notify, readable_vault, AppState, AuthUser};
use crate::db::deletion_requests::{DeletionDecision, DeletionRequest};

#[derive(Deserialize)]
pub(super) struct SubmitRequest {
    vault_id: String,
    path: String,
    reason: Option<String>,
}

pub(super) async fn submit(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SubmitRequest>,
) -> Result<(StatusCode, Json<DeletionRequest>), (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &req.vault_id)?;
    let path = RelPath::new(&req.path).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let reason = req
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let request = state
        .db
        .request_deletion(&vault_id, path.as_str(), &auth.0.id, reason)
        .map_err(err)?
        .ok_or_else(|| not_found("file not found"))?;
    Ok((StatusCode::ACCEPTED, Json(request)))
}

#[derive(Deserialize)]
pub(super) struct VaultQuery {
    vault_id: String,
}

pub(super) async fn list(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(req): Query<VaultQuery>,
) -> Result<Json<Vec<DeletionRequest>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &req.vault_id)?;
    let requester = (!is_admin(&auth.0)).then_some(auth.0.id.as_str());
    let requests = state
        .db
        .list_deletion_requests(&vault_id, requester)
        .map_err(err)?;
    Ok(Json(requests))
}

#[derive(Deserialize)]
pub(super) struct Review {
    approve: bool,
}

pub(super) async fn decide(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<Review>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin required".into()));
    }

    match state
        .db
        .decide_deletion(&id, &auth.0.id, req.approve)
        .map_err(err)?
    {
        DeletionDecision::Approved(vault_id) => notify(&state, &vault_id),
        DeletionDecision::Rejected => {}
        DeletionDecision::NotFound => return Err(not_found("deletion request not found")),
        DeletionDecision::AlreadyDecided => {
            return Err((StatusCode::CONFLICT, "request already decided".into()));
        }
        DeletionDecision::FileChanged => {
            return Err((
                StatusCode::CONFLICT,
                "requested file version has changed".into(),
            ));
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
