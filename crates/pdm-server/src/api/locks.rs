//! File lock endpoints.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use std::collections::HashSet;

use super::dto::{ForceUnlockReq, LockBatchResp, LockInfoDto, LockReq, LockResultDto, LocksQuery};
use super::{err, is_admin, notify, readable_vault, writable_vault, AppState, AuthUser};
use crate::db;

/// Upper bound for a client-requested lease TTL (7 days).
const MAX_LEASE_TTL_SECS: i64 = 7 * 24 * 3600;

/// Resolve the effective lease TTL: request override (bounded to 1s..=7d)
/// or the server-configured default.
fn effective_ttl(requested: Option<i64>, default_ttl: i64) -> i64 {
    requested
        .unwrap_or(default_ttl)
        .clamp(1, MAX_LEASE_TTL_SECS)
}

pub async fn acquire_locks(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<LockReq>,
) -> Result<Json<LockBatchResp>, (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &req.vault_id)?;
    let ttl = effective_ttl(req.ttl_secs, state.config.default_lease_ttl_secs);
    let device = req.device_id.clone().unwrap_or_default();
    let mut results = Vec::new();
    for path in &req.paths {
        match state
            .db
            .acquire_lock(&vault_id, path, &auth.0.id, &auth.0.username, &device, ttl)
        {
            Ok(db::AcquireOutcome::Granted(lock)) => {
                results.push(LockResultDto {
                    path: path.clone(),
                    status: "granted".into(),
                    locked_by: Some(lock.owner_username),
                    expires_at: Some(lock.expires_at),
                    message: None,
                });
            }
            Ok(db::AcquireOutcome::Conflict(lock)) => {
                let owner = lock.owner_username.clone();
                results.push(LockResultDto {
                    path: path.clone(),
                    status: "conflict".into(),
                    locked_by: Some(lock.owner_username),
                    expires_at: Some(lock.expires_at),
                    message: Some(format!("locked by {owner}")),
                });
            }
            Err(e) => {
                results.push(LockResultDto {
                    path: path.clone(),
                    status: "error".into(),
                    locked_by: None,
                    expires_at: None,
                    message: Some(e.to_string()),
                });
            }
        }
    }
    notify(&state, &vault_id);
    Ok(Json(LockBatchResp { results }))
}

pub async fn release_locks(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<LockReq>,
) -> Result<Json<LockBatchResp>, (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &req.vault_id)?;
    let released: HashSet<String> = state
        .db
        .release_locks(
            &vault_id,
            &req.paths,
            &auth.0.id,
            req.device_id.as_deref().unwrap_or_default(),
        )
        .map_err(err)?
        .into_iter()
        .collect();
    let results = req
        .paths
        .iter()
        .map(|p| LockResultDto {
            path: p.clone(),
            status: if released.contains(p) {
                "released"
            } else {
                "not_owned"
            }
            .into(),
            locked_by: None,
            expires_at: None,
            message: None,
        })
        .collect();
    notify(&state, &vault_id);
    Ok(Json(LockBatchResp { results }))
}

pub async fn heartbeat_locks(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<LockReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let vault_id = writable_vault(&state, &auth.0, &req.vault_id)?;
    let ttl = effective_ttl(req.ttl_secs, state.config.default_lease_ttl_secs);
    let device = req.device_id.clone().unwrap_or_default();
    let n = state
        .db
        .heartbeat(&vault_id, &req.paths, &auth.0.id, &device, ttl)
        .map_err(err)?;
    Ok(Json(serde_json::json!({ "refreshed": n })))
}

pub async fn list_locks(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<LocksQuery>,
) -> Result<Json<Vec<LockInfoDto>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let paths: Option<Vec<String>> = q.paths.map(|s| {
        s.split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    });
    let locks = state
        .db
        .get_locks(&vault_id, paths.as_deref())
        .map_err(err)?;
    Ok(Json(
        locks
            .into_iter()
            .map(|l| LockInfoDto {
                path: l.rel_path,
                owner_user: l.owner_username,
                owner_device: l.owner_device_id,
                expires_at: l.expires_at,
            })
            .collect(),
    ))
}

pub async fn force_unlock(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ForceUnlockReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !is_admin(&auth.0) || !state.config.allow_admin_force_unlock {
        return Err((
            StatusCode::FORBIDDEN,
            "admin force-unlock disabled or not permitted".into(),
        ));
    }
    let vault_id = readable_vault(&state, &auth.0, &req.vault_id)?;
    let existed = state.db.force_release(&vault_id, &req.path).map_err(err)?;
    if existed {
        notify(&state, &vault_id);
    }
    tracing::warn!(user = %auth.0.username, path = %req.path, reason = %req.reason, "force unlock");
    Ok(Json(serde_json::json!({ "released": existed })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_is_use_default_and_clamped() {
        assert_eq!(effective_ttl(None, 7200), 7200);
        assert_eq!(effective_ttl(Some(60), 7200), 60);
        assert_eq!(effective_ttl(Some(-5), 7200), 1);
        assert_eq!(effective_ttl(Some(i64::MAX), 7200), MAX_LEASE_TTL_SECS);
    }
}
