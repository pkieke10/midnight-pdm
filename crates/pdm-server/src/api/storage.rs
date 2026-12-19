use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde_json::Value;

use super::{is_admin, AppState, AuthUser};
use crate::backup::Busy;
use crate::maintenance::{Action, Operation};

type HttpError = (StatusCode, String);

fn require_admin(auth: &AuthUser) -> Result<(), HttpError> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin required".into()));
    }
    Ok(())
}

pub(super) async fn overview(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, HttpError> {
    require_admin(&auth)?;
    Ok(Json(state.maintenance.storage(false)))
}

pub(super) async fn vaults(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, HttpError> {
    require_admin(&auth)?;
    Ok(Json(state.maintenance.storage(true)))
}

pub(super) async fn backups(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, HttpError> {
    require_admin(&auth)?;
    Ok(Json(state.maintenance.backups()))
}

pub(super) async fn refresh(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<StatusCode, HttpError> {
    require_admin(&auth)?;
    state.maintenance.refresh(false);
    Ok(StatusCode::ACCEPTED)
}

fn start(
    state: &AppState,
    auth: &AuthUser,
    action: Action,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    require_admin(auth)?;
    if state.config.backup_destination_dir.is_none() {
        return Err((
            StatusCode::CONFLICT,
            "backup destination is unconfigured".into(),
        ));
    }
    let operation = state.maintenance.run(action).map_err(|e| {
        let status = if e.is::<Busy>() {
            StatusCode::CONFLICT
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        (status, e.to_string())
    })?;
    Ok((StatusCode::ACCEPTED, Json(operation)))
}

pub(super) async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    start(&state, &auth, Action::Create)
}

pub(super) async fn verify(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    start(&state, &auth, Action::Verify(id))
}

pub(super) async fn dry_run_gc(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<(StatusCode, Json<Operation>), HttpError> {
    start(&state, &auth, Action::DryRunGc)
}
