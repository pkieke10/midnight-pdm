//! axum REST API (spec §5/§6). Auth: `Authorization: Bearer <token>` where
//! token_hash = blake3(token) is stored per user.

use axum::{
    http::{header, StatusCode},
    routing::{get, post, put},
    Router,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::blobs::{BlobStore, ManifestStore};
use crate::config::ServerConfig;
use crate::db::{Db, User};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub blobs: Arc<dyn BlobStore>,
    pub manifests: Arc<ManifestStore>,
    pub config: Arc<ServerConfig>,
    /// Vault-scoped invalidation events for SSE clients.
    pub events: broadcast::Sender<String>,
    /// Short-lived cache for the GitHub latest-release proxy.
    pub update_cache: Arc<std::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>>>,
    /// Brute-force guard for password login: key -> (fails, locked_until_unix).
    pub login_guard: Arc<std::sync::Mutex<HashMap<String, (u32, i64)>>>,
}

pub fn token_hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

// ---------- auth ----------

#[derive(Clone)]
pub struct AuthUser(pub User);

impl axum::extract::FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, String);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // Bearer header, or ?token= query param (EventSource can't set headers).
        let token = match parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            Some(h) => h
                .strip_prefix("Bearer ")
                .ok_or((StatusCode::UNAUTHORIZED, "expected Bearer token".into()))?
                .to_string(),
            None => {
                let q = parts.uri.query().unwrap_or("");
                q.split('&')
                    .find_map(|p| p.strip_prefix("token="))
                    .map(|s| s.to_string())
                    .ok_or((StatusCode::UNAUTHORIZED, "missing bearer token".into()))?
            }
        };
        let hash = token_hash(&token);
        // API tokens first, then web-UI session tokens.
        let user = match state
            .db
            .user_by_token(&hash)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        {
            Some(u) => Some(u),
            None => state
                .db
                .user_by_session(&hash)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
        };
        let user = user.ok_or((StatusCode::UNAUTHORIZED, "invalid token".into()))?;
        Ok(AuthUser(user))
    }
}

fn is_admin(u: &User) -> bool {
    u.role == "admin"
}

fn err(e: anyhow::Error) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn not_found(msg: &str) -> (StatusCode, String) {
    (StatusCode::NOT_FOUND, msg.to_string())
}

/// Resolve a vault id-or-name path/query param to the canonical vault id.
fn resolve_vault(state: &AppState, id_or_name: &str) -> Result<String, (StatusCode, String)> {
    state
        .db
        .get_vault(id_or_name)
        .map_err(err)?
        .map(|v| v.id)
        .ok_or_else(|| not_found("vault not found"))
}

fn notify(state: &AppState, vault_id: &str) {
    let _ = state.events.send(vault_id.to_string());
}

// ---------- request/response DTOs ----------

pub async fn ping() -> &'static str {
    "midnight-pdm ok"
}

// ---------- submodules ----------
pub(crate) mod auth;
pub(crate) mod chunks;
pub(crate) mod dto;
pub(crate) mod files;
pub(crate) mod locks;
pub(crate) mod manifests;
pub(crate) mod users;
pub(crate) mod vaults;
pub(crate) mod web;

pub use auth::hash_password;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| async { axum::response::Redirect::to("/ui") }))
        .route("/ui", get(web::web_ui_root))
        .route("/ui/{*path}", get(web::web_index))
        .route("/ui/logo.png", get(web::web_logo_png))
        .route("/api/v1/ping", get(ping))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/set_password", post(auth::set_password))
        .route("/api/v1/auth/session", post(auth::create_session_token))
        .route("/api/v1/update/latest", get(web::update_latest))
        .route(
            "/api/v1/vaults",
            get(vaults::list_vaults).post(vaults::create_vault),
        )
        .route(
            "/api/v1/admin/users",
            get(users::list_users).post(users::create_user),
        )
        .route("/api/v1/chunks/missing", post(chunks::missing_chunks))
        .route(
            "/api/v1/chunks/{hash}",
            put(chunks::put_chunk).get(chunks::get_chunk),
        )
        .route("/api/v1/manifests/commit", post(manifests::commit_manifest))
        .route(
            "/api/v1/files",
            get(files::list_files).delete(files::delete_file),
        )
        .route("/api/v1/files/download", get(files::download_file))
        .route("/api/v1/files/preview", get(files::preview_file))
        .route("/api/v1/versions", get(files::file_versions))
        .route("/api/v1/manifests", get(files::get_manifest))
        .route("/api/v1/changes", get(files::changes))
        .route("/api/v1/changes/stream", get(web::changes_stream))
        .route("/api/v1/locks/acquire", post(locks::acquire_locks))
        .route("/api/v1/locks/release", post(locks::release_locks))
        .route("/api/v1/locks/heartbeat", post(locks::heartbeat_locks))
        .route("/api/v1/locks", get(locks::list_locks))
        .route("/api/v1/locks/force", post(locks::force_unlock))
        .with_state(state)
}
