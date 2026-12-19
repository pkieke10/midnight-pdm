//! Vault listing/creation.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;

use super::dto::{CreateVaultReq, VaultDto};
use super::{err, is_admin, AppState, AuthUser};

pub async fn list_vaults(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<VaultDto>>, (StatusCode, String)> {
    let vaults = state.db.vaults_for_user(&auth.0.id).map_err(err)?;
    Ok(Json(
        vaults
            .into_iter()
            .map(|v| VaultDto {
                id: v.id,
                name: v.name,
            })
            .collect(),
    ))
}

pub async fn create_vault(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateVaultReq>,
) -> Result<Json<VaultDto>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    let name = req.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err((
            StatusCode::BAD_REQUEST,
            "vault name must be 1-128 characters".into(),
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_vault(&id, name)
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(VaultDto {
        id,
        name: name.to_string(),
    }))
}
