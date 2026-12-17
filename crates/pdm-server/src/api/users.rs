//! Admin user management.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use uuid;

use super::auth::hash_password;
use super::dto::{CreateUserReq, CreatedUserDto, UserDto};
use super::{err, is_admin, token_hash, AppState, AuthUser};

pub async fn create_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateUserReq>,
) -> Result<Json<CreatedUserDto>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    if !["admin", "member", "readonly"].contains(&req.role.as_str()) {
        return Err((StatusCode::BAD_REQUEST, "invalid role".into()));
    }
    let pw_hash = match req.password.as_deref() {
        Some(p) if p.len() >= 8 => {
            Some(hash_password(p).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?)
        }
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "password must be at least 8 characters".into(),
            ));
        }
        None => None,
    };
    let token = uuid::Uuid::new_v4().to_string() + &uuid::Uuid::new_v4().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_user(
            &id,
            &req.username,
            &token_hash(&token),
            &req.role,
            pw_hash.as_deref(),
        )
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(CreatedUserDto {
        id,
        username: req.username,
        role: req.role,
        token,
    }))
}

pub async fn list_users(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<UserDto>>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    let users = state.db.list_users().map_err(err)?;
    Ok(Json(
        users
            .into_iter()
            .map(|u| UserDto {
                id: u.id,
                username: u.username,
                role: u.role,
            })
            .collect(),
    ))
}
