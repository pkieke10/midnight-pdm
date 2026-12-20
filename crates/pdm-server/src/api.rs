//! axum REST API (spec §5/§6). Auth: `Authorization: Bearer <token>` where
//! token_hash = blake3(token) is stored per user.

use axum::{
    http::{header, StatusCode},
    routing::{delete, get, post, put},
    Router,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::blobs::{BlobStore, ManifestStore};
use crate::config::ServerConfig;
use crate::db::permissions::VaultAccess;
use crate::db::{Db, User};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub blobs: Arc<dyn BlobStore>,
    pub manifests: Arc<ManifestStore>,
    pub config: Arc<ServerConfig>,
    pub maintenance: Arc<crate::maintenance::Maintenance>,
    /// Vault-scoped invalidation events for SSE clients.
    pub events: broadcast::Sender<String>,
    /// Short-lived cache for the GitHub latest-release proxy.
    pub update_cache: Arc<std::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>>>,
    /// Brute-force guard for password login: key -> (fails, locked_until_unix).
    pub login_guard: Arc<std::sync::Mutex<HashMap<String, (u32, i64)>>>,
}

/// Hash a bearer token with BLAKE3; only this hash is stored server-side.
pub fn token_hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// Generate a high-entropy bearer token (two UUIDv4s).
pub fn new_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4())
}

// ---------- auth ----------

/// Authenticated caller resolved from a bearer token or session token.
#[derive(Clone)]
pub struct AuthUser(pub User);

/// Extract the bearer token from `Authorization: Bearer …` or `?token=`
/// (EventSource cannot set headers).
fn bearer_token(parts: &axum::http::request::Parts) -> Result<String, (StatusCode, String)> {
    match parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        Some(h) => h
            .strip_prefix("Bearer ")
            .map(str::to_string)
            .ok_or((StatusCode::UNAUTHORIZED, "expected Bearer token".into())),
        None => parts
            .uri
            .query()
            .unwrap_or("")
            .split('&')
            .find_map(|p| p.strip_prefix("token="))
            .map(str::to_string)
            .ok_or((StatusCode::UNAUTHORIZED, "missing bearer token".into())),
    }
}

impl axum::extract::FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, String);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts)?;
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

/// Reject read-only users from mutating endpoints.
fn require_writer(user: &User) -> Result<(), (StatusCode, String)> {
    match user.role.as_str() {
        "admin" | "member" => Ok(()),
        _ => Err((StatusCode::FORBIDDEN, "write permission required".into())),
    }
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

fn vault_access(
    state: &AppState,
    user: &User,
    vault: &str,
) -> Result<VaultAccess, (StatusCode, String)> {
    state
        .db
        .vault_access(&user.id, vault)
        .map_err(err)?
        .ok_or_else(|| not_found("vault not found"))
}

fn readable_vault(
    state: &AppState,
    user: &User,
    vault: &str,
) -> Result<String, (StatusCode, String)> {
    Ok(vault_access(state, user, vault)?.vault_id)
}

fn writable_vault(
    state: &AppState,
    user: &User,
    vault: &str,
) -> Result<String, (StatusCode, String)> {
    let access = vault_access(state, user, vault)?;
    if !access.write {
        return Err((
            StatusCode::FORBIDDEN,
            "vault editor permission required".into(),
        ));
    }
    Ok(access.vault_id)
}

fn notify(state: &AppState, vault_id: &str) {
    let _ = state.events.send(vault_id.to_string());
}

// ---------- request/response DTOs ----------

/// Simple liveness probe.
pub async fn ping() -> &'static str {
    "midnight-pdm ok"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(uri: &str, auth: Option<&str>) -> axum::http::request::Parts {
        let mut b = axum::http::Request::builder().uri(uri);
        if let Some(a) = auth {
            b = b.header(header::AUTHORIZATION, a);
        }
        b.body(()).unwrap().into_parts().0
    }

    #[test]
    fn bearer_token_sources() {
        assert_eq!(
            bearer_token(&parts("/x", Some("Bearer abc"))).unwrap(),
            "abc"
        );
        assert_eq!(
            bearer_token(&parts("/x?vault_id=v&token=qry", None)).unwrap(),
            "qry"
        );
        assert!(bearer_token(&parts("/x", Some("Basic abc"))).is_err());
        assert!(bearer_token(&parts("/x", None)).is_err());
        // Header takes precedence over query.
        assert_eq!(
            bearer_token(&parts("/x?token=qry", Some("Bearer hdr"))).unwrap(),
            "hdr"
        );
    }

    #[test]
    fn writer_role_gate() {
        let ro = User {
            id: "1".into(),
            username: "ro".into(),
            role: "readonly".into(),
        };
        let member = User {
            id: "2".into(),
            username: "m".into(),
            role: "member".into(),
        };
        assert_eq!(require_writer(&ro).unwrap_err().0, StatusCode::FORBIDDEN);
        assert!(require_writer(&member).is_ok());
    }

    #[test]
    fn tokens_are_unique_and_hashable() {
        let a = new_token();
        let b = new_token();
        assert_ne!(a, b);
        assert_eq!(token_hash(&a).len(), 64);
    }
}

// ---------- submodules ----------
pub(crate) mod auth;
pub(crate) mod checkpoints;
pub(crate) mod chunks;
mod deletion_requests;
pub(crate) mod dto;
pub(crate) mod files;
pub(crate) mod locks;
pub(crate) mod manifests;
mod permissions;
mod storage;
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
        .route("/api/v1/admin/users", delete(users::delete_user))
        .route(
            "/api/v1/admin/users/password",
            post(users::reset_user_password),
        )
        .route(
            "/api/v1/admin/users/{user_id}/role",
            put(permissions::update_account_role),
        )
        .route(
            "/api/v1/admin/users/{user_id}/vaults",
            get(permissions::list_grants),
        )
        .route(
            "/api/v1/admin/users/{user_id}/vaults/{vault_id}",
            put(permissions::set_grant).delete(permissions::remove_grant),
        )
        .route("/api/v1/admin/storage", get(storage::overview))
        .route("/api/v1/admin/storage/vaults", get(storage::vaults))
        .route("/api/v1/admin/storage/refresh", post(storage::refresh))
        .route("/api/v1/admin/backups", get(storage::backups))
        .route("/api/v1/admin/backups/create", post(storage::create))
        .route("/api/v1/admin/backups/{id}/verify", post(storage::verify))
        .route(
            "/api/v1/admin/backups/gc/dry-run",
            post(storage::dry_run_gc),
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
        .route(
            "/api/v1/files/deletion-requests",
            get(deletion_requests::list).post(deletion_requests::submit),
        )
        .route(
            "/api/v1/files/deletion-requests/{id}",
            post(deletion_requests::decide),
        )
        .route("/api/v1/files/download", get(files::download_file))
        .route("/api/v1/files/preview", get(files::preview_file))
        .route("/api/v1/versions", get(files::file_versions))
        .route(
            "/api/v1/checkpoints",
            get(checkpoints::list).post(checkpoints::create),
        )
        .route(
            "/api/v1/checkpoints/{id}",
            put(checkpoints::pin).delete(checkpoints::delete),
        )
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
