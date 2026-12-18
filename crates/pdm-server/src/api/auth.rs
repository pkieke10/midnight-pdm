//! Authentication endpoints: token login, password login -> session,
//! set_password, session-token issuance. Includes password hashing.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde::Serialize;

use super::dto::SetPasswordReq;
use super::{err, is_admin, new_token, not_found, token_hash, AppState, AuthUser};
use crate::db;

#[derive(Deserialize)]
pub struct LoginReq {
    pub username: String,
    /// API token (daemon/CLI auth).
    #[serde(default)]
    pub token: Option<String>,
    /// Password (web UI auth; issues a session token).
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Serialize)]
pub struct LoginResp {
    pub user_id: String,
    pub username: String,
    pub role: String,
    /// Session bearer token — present only for password logins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// Sessions last 30 days; clients can re-login anytime.
const SESSION_TTL_SECS: i64 = 30 * 24 * 3600;

/// Hash a password with Argon2id and a random salt.
pub fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    use argon2::password_hash::rand_core::OsRng;
    use argon2::{Argon2, PasswordHasher};
    let salt = argon2::password_hash::SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
}

fn verify_password(hash: &str, password: &str) -> bool {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn login_guard(
    state: &AppState,
) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, (u32, i64)>> {
    state
        .login_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Optional peer IP — present only when the server was started with
/// `into_make_service_with_connect_info` (always true in production).
#[derive(Clone, Copy)]
pub struct PeerIp(pub Option<std::net::IpAddr>);

impl axum::extract::FromRequestParts<AppState> for PeerIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        Ok(PeerIp(ip))
    }
}

pub async fn login(
    State(state): State<AppState>,
    PeerIp(peer): PeerIp,
    Json(req): Json<LoginReq>,
) -> Result<Json<LoginResp>, (StatusCode, String)> {
    // Token auth (daemon/CLI)
    if let Some(token) = req.token.as_deref() {
        let hash = token_hash(token);
        let user = state
            .db
            .user_by_token(&hash)
            .map_err(err)?
            .ok_or((StatusCode::UNAUTHORIZED, "invalid credentials".into()))?;
        if user.username != req.username {
            return Err((StatusCode::UNAUTHORIZED, "username/token mismatch".into()));
        }
        return Ok(Json(LoginResp {
            user_id: user.id,
            username: user.username,
            role: user.role,
            token: None,
        }));
    }

    // Password auth (web UI) -> session token
    let password = req
        .password
        .ok_or((StatusCode::BAD_REQUEST, "token or password required".into()))?;

    // Brute-force throttle: 5 failures locks the ip+username pair for 60s.
    let ip = peer.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    let guard_key = format!("{}:{}", ip, req.username.to_lowercase());
    {
        let g = login_guard(&state);
        if let Some((_, until)) = g.get(&guard_key) {
            if *until > db::now() {
                return Err((
                    StatusCode::TOO_MANY_REQUESTS,
                    "too many failed attempts; try again later".into(),
                ));
            }
        }
    }
    let fail = |state: &AppState| {
        let mut g = login_guard(state);
        let e = g.entry(guard_key.clone()).or_insert((0, 0));
        e.0 += 1;
        if e.0 >= 5 {
            e.1 = db::now() + 60;
            e.0 = 0;
        }
    };

    let user = state
        .db
        .user_by_name(&req.username)
        .map_err(err)?
        .ok_or_else(|| {
            fail(&state);
            (StatusCode::UNAUTHORIZED, "invalid credentials".into())
        })?;
    let stored = state
        .db
        .password_hash_for(&req.username)
        .map_err(err)?
        .ok_or_else(|| {
            fail(&state);
            (
                StatusCode::UNAUTHORIZED,
                "no password set for this user".into(),
            )
        })?;
    if !verify_password(&stored, &password) {
        fail(&state);
        return Err((StatusCode::UNAUTHORIZED, "invalid credentials".into()));
    }
    login_guard(&state).remove(&guard_key);
    let session_token = new_token();
    state
        .db
        .create_session(&token_hash(&session_token), &user.id, SESSION_TTL_SECS)
        .map_err(err)?;
    Ok(Json(LoginResp {
        user_id: user.id,
        username: user.username,
        role: user.role,
        token: Some(session_token),
    }))
}

/// Issue a longer-lived session token for the caller (e.g. daemon/device
/// tokens after a web-UI password login). `ttl_days` capped at 10 years.
#[derive(Deserialize)]
pub struct SessionReq {
    #[serde(default = "default_session_days")]
    pub ttl_days: i64,
}
fn default_session_days() -> i64 {
    30
}

#[derive(Serialize)]
pub struct SessionResp {
    pub token: String,
    pub expires_in_days: i64,
}

pub async fn create_session_token(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SessionReq>,
) -> Result<Json<SessionResp>, (StatusCode, String)> {
    let days = req.ttl_days.clamp(1, 3650);
    let token = new_token();
    state
        .db
        .create_session(&token_hash(&token), &auth.0.id, days * 24 * 3600)
        .map_err(err)?;
    Ok(Json(SessionResp {
        token,
        expires_in_days: days,
    }))
}

/// Set (or change) the caller's password. Admins may pass `username` to set
/// another user's password.
pub async fn set_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SetPasswordReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if req.password.len() < 8 {
        return Err((
            StatusCode::BAD_REQUEST,
            "password must be at least 8 characters".into(),
        ));
    }
    let target = req
        .username
        .clone()
        .unwrap_or_else(|| auth.0.username.clone());
    if target != auth.0.username && !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    state
        .db
        .user_by_name(&target)
        .map_err(err)?
        .ok_or_else(|| not_found("user not found"))?;
    let hash = hash_password(&req.password)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.db.set_password_hash(&target, &hash).map_err(err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_roundtrip_and_rejection() {
        let hash = hash_password("correct-horse-battery").unwrap();
        assert!(verify_password(&hash, "correct-horse-battery"));
        assert!(!verify_password(&hash, "wrong-password"));
        assert!(!verify_password(
            "not-an-argon2-hash",
            "correct-horse-battery"
        ));
    }

    #[test]
    fn same_password_gets_unique_salt() {
        let a = hash_password("same-password").unwrap();
        let b = hash_password("same-password").unwrap();
        assert_ne!(a, b);
        assert!(verify_password(&a, "same-password"));
        assert!(verify_password(&b, "same-password"));
    }
}
