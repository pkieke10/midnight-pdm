//! Admin user management.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use uuid;

use super::auth::hash_password;
use super::dto::{CreateUserReq, CreatedUserDto, UserDto};
use super::{err, is_admin, new_token, not_found, token_hash, AppState, AuthUser};

#[derive(Deserialize)]
pub struct ResetPasswordReq {
    pub username: String,
    pub password: String,
}

pub async fn create_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateUserReq>,
) -> Result<Json<CreatedUserDto>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    let username = req.username.trim();
    if username.is_empty() || username.len() > 64 {
        return Err((
            StatusCode::BAD_REQUEST,
            "username must be 1-64 characters".into(),
        ));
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
    let token = new_token();
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_user(
            &id,
            username,
            &token_hash(&token),
            &req.role,
            pw_hash.as_deref(),
        )
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(CreatedUserDto {
        id,
        username: username.to_string(),
        role: req.role,
        token,
    }))
}

pub async fn delete_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateUserReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    let username = req.username.trim();
    if username.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "username required".into()));
    }
    if username == auth.0.username {
        return Err((StatusCode::BAD_REQUEST, "cannot delete yourself".into()));
    }
    state
        .db
        .user_by_name(username)
        .map_err(err)?
        .ok_or_else(|| not_found("user not found"))?;
    state.db.delete_user(username).map_err(err)?;
    Ok(Json(serde_json::json!({"ok": true})))
}

pub async fn reset_user_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ResetPasswordReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    if req.password.len() < 8 {
        return Err((
            StatusCode::BAD_REQUEST,
            "password must be at least 8 characters".into(),
        ));
    }
    state
        .db
        .user_by_name(&req.username)
        .map_err(err)?
        .ok_or_else(|| not_found("user not found"))?;
    let hash = hash_password(&req.password)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state
        .db
        .set_password_hash(&req.username, &hash)
        .map_err(err)?;
    Ok(Json(serde_json::json!({"ok": true})))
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
