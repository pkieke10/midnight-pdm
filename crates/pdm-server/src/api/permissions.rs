use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;

use super::{err, is_admin, not_found, notify, resolve_vault, AppState, AuthUser};
use crate::db::permissions::{VaultGrant, VaultRole};

fn require_admin(auth: &AuthUser) -> Result<(), (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin required".into()));
    }
    Ok(())
}

fn target_role(state: &AppState, user: &str) -> Result<String, (StatusCode, String)> {
    state
        .db
        .account_role(user)
        .map_err(err)?
        .ok_or_else(|| not_found("user not found"))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MemberRole {
    Member,
    Readonly,
}

#[derive(Deserialize)]
pub(super) struct AccountRoleUpdate {
    role: MemberRole,
}

pub(super) async fn update_account_role(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(user): Path<String>,
    Json(req): Json<AccountRoleUpdate>,
) -> Result<StatusCode, (StatusCode, String)> {
    require_admin(&auth)?;
    let role = match req.role {
        MemberRole::Member => "member",
        MemberRole::Readonly => "readonly",
    };
    if !state.db.set_member_account_role(&user, role).map_err(err)? {
        return Err(match target_role(&state, &user) {
            Ok(_) => (
                StatusCode::CONFLICT,
                "administrator roles cannot be changed here".into(),
            ),
            Err(error) => error,
        });
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn list_grants(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(user): Path<String>,
) -> Result<Json<Vec<VaultGrant>>, (StatusCode, String)> {
    require_admin(&auth)?;
    target_role(&state, &user)?;
    Ok(Json(state.db.list_vault_grants(&user).map_err(err)?))
}

#[derive(Deserialize)]
pub(super) struct GrantUpdate {
    role: VaultRole,
    #[serde(default)]
    can_delete: bool,
}

pub(super) async fn set_grant(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((user, vault)): Path<(String, String)>,
    Json(req): Json<GrantUpdate>,
) -> Result<StatusCode, (StatusCode, String)> {
    require_admin(&auth)?;
    let vault = resolve_vault(&state, &vault)?;
    target_role(&state, &user)?;
    if matches!(req.role, VaultRole::Viewer) && req.can_delete {
        return Err((
            StatusCode::BAD_REQUEST,
            "viewers cannot have direct delete permission".into(),
        ));
    }
    if !state
        .db
        .set_vault_grant(&user, &vault, req.role, req.can_delete)
        .map_err(err)?
    {
        return Err((
            StatusCode::CONFLICT,
            "grant conflicts with the user's account role".into(),
        ));
    }
    notify(&state, &vault);
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_grant(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((user, vault)): Path<(String, String)>,
) -> Result<StatusCode, (StatusCode, String)> {
    require_admin(&auth)?;
    let vault = resolve_vault(&state, &vault)?;
    target_role(&state, &user)?;
    state.db.remove_vault_grant(&user, &vault).map_err(err)?;
    notify(&state, &vault);
    Ok(StatusCode::NO_CONTENT)
}
