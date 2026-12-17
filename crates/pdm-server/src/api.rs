//! axum REST API (spec §5/§6). Auth: `Authorization: Bearer <token>` where
//! token_hash = blake3(token) is stored per user.

use axum::{
    body::Bytes,
    extract::{Path as AxPath, Query, State},
    http::{header, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    response::{Html, IntoResponse},
    routing::{get, post, put},
    Json, Router,
};
use pdm_core::manifest::Manifest;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::blobs::{BlobStore, ManifestStore};
use crate::config::ServerConfig;
use crate::db::{self, Db, User};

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
        let header = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "missing bearer token".into()))?;
        let token = header
            .strip_prefix("Bearer ")
            .ok_or((StatusCode::UNAUTHORIZED, "expected Bearer token".into()))?;
        let hash = token_hash(token);
        // API tokens first, then web-UI session tokens.
        let user = match state.db.user_by_token(&hash).map_err(|e| {
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })? {
            Some(u) => Some(u),
            None => state.db.user_by_session(&hash).map_err(|e| {
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
            })?,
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

#[derive(Deserialize)]
pub struct CreateVaultReq {
    pub name: String,
}

#[derive(Serialize)]
pub struct VaultDto {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
pub struct CreateUserReq {
    pub username: String,
    #[serde(default = "default_role")]
    pub role: String,
    /// Optional password for web-UI login. If omitted the user can only
    /// authenticate with their API token until a password is set.
    #[serde(default)]
    pub password: Option<String>,
}
fn default_role() -> String {
    "member".into()
}

#[derive(Serialize)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub role: String,
}

#[derive(Serialize)]
pub struct CreatedUserDto {
    pub id: String,
    pub username: String,
    pub role: String,
    /// Returned exactly once at creation.
    pub token: String,
}

#[derive(Deserialize)]
pub struct MissingChunksReq {
    pub hashes: Vec<String>,
}

#[derive(Serialize)]
pub struct MissingChunksResp {
    pub missing: Vec<String>,
}

#[derive(Deserialize)]
pub struct CommitManifestReq {
    /// Full manifest JSON per spec §6.3.
    pub manifest: serde_json::Value,
}

#[derive(Serialize)]
pub struct CommitManifestResp {
    pub version: i64,
    pub manifest_hash: String,
}

#[derive(Deserialize)]
pub struct SetPasswordReq {
    pub password: String,
    /// Admins may set another user's password; regular users set their own.
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Deserialize)]
pub struct PathQuery {
    pub vault_id: String,
    pub path: String,
}

#[derive(Serialize)]
pub struct FileDto {
    pub rel_path: String,
    pub latest_version: i64,
    pub latest_manifest: Option<String>,
    pub is_deleted: bool,
    pub updated_at: i64,
}

#[derive(Serialize)]
pub struct VersionDto {
    pub version: i64,
    pub manifest_hash: String,
    pub file_size: i64,
    pub file_hash: String,
    pub author_user_id: String,
    pub device_id: String,
    pub comment: String,
    pub created_at: i64,
}

#[derive(Deserialize)]
pub struct ListFilesQuery {
    pub vault_id: String,
    #[serde(default)]
    pub include_deleted: bool,
}

#[derive(Deserialize)]
pub struct ChangesQuery {
    pub vault_id: String,
    #[serde(default)]
    pub since_seq: i64,
    #[serde(default = "default_limit")]
    pub limit: i64,
}
fn default_limit() -> i64 {
    500
}

#[derive(Serialize)]
pub struct ChangeDto {
    pub seq: i64,
    pub rel_path: String,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub created_at: i64,
}

#[derive(Deserialize)]
pub struct LockReq {
    pub vault_id: String,
    pub paths: Vec<String>,
    pub ttl_secs: Option<i64>,
    #[serde(default)]
    pub device_id: Option<String>,
}

#[derive(Serialize)]
pub struct LockResultDto {
    pub path: String,
    pub status: String, // granted | conflict | error | released
    pub locked_by: Option<String>,
    pub expires_at: Option<i64>,
    pub message: Option<String>,
}

#[derive(Serialize)]
pub struct LockBatchResp {
    pub results: Vec<LockResultDto>,
}

#[derive(Deserialize)]
pub struct ForceUnlockReq {
    pub vault_id: String,
    pub path: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Deserialize)]
pub struct LocksQuery {
    pub vault_id: String,
    /// Comma-separated paths; omit for all active locks in the vault.
    pub paths: Option<String>,
}

#[derive(Serialize)]
pub struct LockInfoDto {
    pub path: String,
    pub owner_user: String,
    pub owner_device: String,
    pub expires_at: i64,
}

// ---------- handlers ----------

pub async fn ping() -> &'static str {
    "midnight-pdm ok"
}

pub async fn login(
    State(state): State<AppState>,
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
    let user = state
        .db
        .user_by_name(&req.username)
        .map_err(err)?
        .ok_or((StatusCode::UNAUTHORIZED, "invalid credentials".into()))?;
    let stored = state
        .db
        .password_hash_for(&req.username)
        .map_err(err)?
        .ok_or((StatusCode::UNAUTHORIZED, "no password set for this user".into()))?;
    if !verify_password(&stored, &password) {
        return Err((StatusCode::UNAUTHORIZED, "invalid credentials".into()));
    }
    let session_token = uuid::Uuid::new_v4().to_string()
        + &uuid::Uuid::new_v4().to_string();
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
    let token = uuid::Uuid::new_v4().to_string() + &uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_session(&token_hash(&token), &auth.0.id, days * 24 * 3600)
        .map_err(err)?;
    Ok(Json(SessionResp { token, expires_in_days: days }))
}

/// Set (or change) the caller's password. Admins may pass `username` to set
/// another user's password.
pub async fn set_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SetPasswordReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if req.password.len() < 8 {
        return Err((StatusCode::BAD_REQUEST, "password must be at least 8 characters".into()));
    }
    let target = req.username.clone().unwrap_or_else(|| auth.0.username.clone());
    if target != auth.0.username && !is_admin(&auth.0) {
        return Err((StatusCode::FORBIDDEN, "admin only".into()));
    }
    let hash = hash_password(&req.password)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.db.set_password_hash(&target, &hash).map_err(err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_vaults(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> Result<Json<Vec<VaultDto>>, (StatusCode, String)> {
    let vaults = state.db.list_vaults().map_err(err)?;
    Ok(Json(
        vaults
            .into_iter()
            .map(|v| VaultDto { id: v.id, name: v.name })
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
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_vault(&id, &req.name)
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(VaultDto { id, name: req.name }))
}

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
        Some(p) if p.len() >= 8 => Some(
            hash_password(p).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
        ),
        Some(_) => {
            return Err((StatusCode::BAD_REQUEST, "password must be at least 8 characters".into()));
        }
        None => None,
    };
    let token = uuid::Uuid::new_v4().to_string()
        + &uuid::Uuid::new_v4().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    state
        .db
        .create_user(&id, &req.username, &token_hash(&token), &req.role, pw_hash.as_deref())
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
            .map(|u| UserDto { id: u.id, username: u.username, role: u.role })
            .collect(),
    ))
}

pub async fn missing_chunks(
    State(state): State<AppState>,
    _auth: AuthUser,
    Json(req): Json<MissingChunksReq>,
) -> Result<Json<MissingChunksResp>, (StatusCode, String)> {
    let missing = state.db.missing_chunks(&req.hashes).map_err(err)?;
    Ok(Json(MissingChunksResp { missing }))
}

/// Upload a chunk. `hash` path param = BLAKE3 of the *uncompressed* chunk.
/// Query `codec=zstd|none` describes the wire/storage encoding of the body.
pub async fn put_chunk(
    State(state): State<AppState>,
    _auth: AuthUser,
    AxPath(hash): AxPath<String>,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    let codec = q.get("codec").map(String::as_str).unwrap_or("zstd");
    if !["zstd", "none"].contains(&codec) {
        return Err((StatusCode::BAD_REQUEST, "codec must be zstd|none".into()));
    }
    if body.is_empty() || body.len() > 64 * 1024 * 1024 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "bad chunk size".into()));
    }
    // Verify content: decode if zstd, then check blake3 == hash.
    let raw = if codec == "zstd" {
        zstd::stream::decode_all(&body[..])
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("zstd decode: {e}")))?
    } else {
        body.to_vec()
    };
    let actual = blake3::hash(&raw).to_hex().to_string();
    if actual != hash {
        return Err((StatusCode::BAD_REQUEST, "chunk hash mismatch".into()));
    }
    state.blobs.put(&hash, &body).map_err(err)?;
    state
        .db
        .put_chunk(&hash, raw.len() as i64, body.len() as i64, codec, &hash)
        .map_err(err)?;
    Ok(StatusCode::CREATED)
}

pub async fn get_chunk(
    State(state): State<AppState>,
    _auth: AuthUser,
    AxPath(hash): AxPath<String>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let data = state.blobs.get(&hash).map_err(|_| not_found("chunk not found"))?;
    let codec = state
        .db
        .get_chunk(&hash)
        .map_err(err)?
        .map(|c| c.codec)
        .unwrap_or_else(|| "zstd".into());
    let mut resp = data.into_response();
    resp.headers_mut()
        .insert("x-pdm-codec", codec.parse().unwrap());
    Ok(resp)
}

/// Commit a manifest: stores manifest JSON, records new file version,
/// appends change log. All chunks referenced must already be uploaded.
pub async fn commit_manifest(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CommitManifestReq>,
) -> Result<Json<CommitManifestResp>, (StatusCode, String)> {
    let manifest: Manifest =
        serde_json::from_value(req.manifest).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if manifest.schema_version != 1 {
        return Err((StatusCode::BAD_REQUEST, "unsupported schema_version".into()));
    }
    let vault_id = resolve_vault(&state, &manifest.vault_id)?;

    // All referenced chunks must exist.
    let hashes: Vec<String> = manifest.chunks.iter().map(|c| c.hash.clone()).collect();
    let missing = state.db.missing_chunks(&hashes).map_err(err)?;
    if !missing.is_empty() {
        return Err((
            StatusCode::CONFLICT,
            format!("missing chunks: {}", missing.join(",")),
        ));
    }

    let canonical = manifest
        .canonical_json()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let manifest_hash = blake3::hash(&canonical).to_hex().to_string();
    state.manifests.put(&manifest_hash, &canonical).map_err(err)?;

    let device_id = if manifest.device_id.is_empty() {
        "unknown".to_string()
    } else {
        manifest.device_id.clone()
    };
    let comment = manifest.comment.clone();
    let version = state
        .db
        .commit_version(
            &vault_id,
            &manifest.rel_path,
            &manifest_hash,
            manifest.file_size as i64,
            &manifest.file_hash,
            &auth.0.id,
            &device_id,
            &comment,
            &serde_json::json!({
                "manifest_hash": manifest_hash,
                "file_size": manifest.file_size,
                "file_hash": manifest.file_hash,
                "author": manifest.author,
            })
            .to_string(),
        )
        .map_err(err)?;
    notify(&state, &vault_id);
    Ok(Json(CommitManifestResp { version, manifest_hash }))
}

pub async fn delete_file(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<PathQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    if auth.0.role == "readonly" {
        return Err((StatusCode::FORBIDDEN, "readonly user".into()));
    }
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    state.db.mark_deleted(&vault_id, &q.path).map_err(err)?;
    notify(&state, &vault_id);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_files(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<ListFilesQuery>,
) -> Result<Json<Vec<FileDto>>, (StatusCode, String)> {
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    let files = state.db.list_files(&vault_id, q.include_deleted).map_err(err)?;
    Ok(Json(
        files
            .into_iter()
            .map(|f| FileDto {
                rel_path: f.rel_path,
                latest_version: f.latest_version,
                latest_manifest: f.latest_manifest,
                is_deleted: f.is_deleted,
                updated_at: f.updated_at,
            })
            .collect(),
    ))
}

pub async fn file_versions(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<PathQuery>,
) -> Result<Json<Vec<VersionDto>>, (StatusCode, String)> {
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    let versions = state.db.file_versions(&vault_id, &q.path).map_err(err)?;
    Ok(Json(
        versions
            .into_iter()
            .map(|v| VersionDto {
                version: v.version,
                manifest_hash: v.manifest_hash,
                file_size: v.file_size,
                file_hash: v.file_hash,
                author_user_id: v.author_user_id,
                device_id: v.device_id,
                comment: v.comment,
                created_at: v.created_at,
            })
            .collect(),
    ))
}

pub async fn get_manifest(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<PathQueryVersion>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    let v = state
        .db
        .get_version(&vault_id, &q.path, q.version)
        .map_err(err)?
        .ok_or_else(|| not_found("version not found"))?;
    let bytes = state
        .manifests
        .get(&v.manifest_hash)
        .map_err(|_| not_found("manifest not found"))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

#[derive(Deserialize)]
pub struct PathQueryVersion {
    pub vault_id: String,
    pub path: String,
    pub version: i64,
}

pub async fn changes(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<ChangesQuery>,
) -> Result<Json<Vec<ChangeDto>>, (StatusCode, String)> {
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    let rows = state
        .db
        .changes_since(&vault_id, q.since_seq, q.limit)
        .map_err(err)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| ChangeDto {
                seq: r.seq,
                rel_path: r.rel_path,
                event_type: r.event_type,
                payload: serde_json::from_str(&r.payload_json).unwrap_or(serde_json::json!({})),
                created_at: r.created_at,
            })
            .collect(),
    ))
}

/// SSE stream of vault invalidations. Clients should re-poll /changes.
pub async fn changes_stream(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<ChangesStreamQuery>,
) -> Sse<impl futures::Stream<Item = Result<Event, std::convert::Infallible>>> {
    // Resolve name->id so events (which carry canonical ids) match.
    let resolved = state
        .db
        .get_vault(&q.vault_id)
        .ok()
        .flatten()
        .map(|v| v.id)
        .unwrap_or_else(|| q.vault_id.clone());
    let vault_id = resolved;
    let mut rx = state.events.subscribe();
    let stream = async_stream::stream! {
        yield Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"));
        loop {
            match rx.recv().await {
                Ok(vault) => {
                    if vault == vault_id {
                        yield Ok(Event::default().event("changed").data(vault));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    yield Ok(Event::default().event("changed").data("*"));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Deserialize)]
pub struct ChangesStreamQuery {
    pub vault_id: String,
}

pub async fn acquire_locks(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<LockReq>,
) -> Result<Json<LockBatchResp>, (StatusCode, String)> {
    if auth.0.role == "readonly" {
        return Err((StatusCode::FORBIDDEN, "readonly user".into()));
    }
    let vault_id = resolve_vault(&state, &req.vault_id)?;
    let ttl = req.ttl_secs.unwrap_or(state.config.default_lease_ttl_secs);
    let device = req.device_id.clone().unwrap_or_default();
    let mut results = Vec::new();
    for path in &req.paths {
        match state.db.acquire_lock(
            &vault_id,
            path,
            &auth.0.id,
            &auth.0.username,
            &device,
            ttl,
        ) {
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
    let vault_id = resolve_vault(&state, &req.vault_id)?;
    let released = state
        .db
        .release_locks(&vault_id, &req.paths, &auth.0.id)
        .map_err(err)?;
    let results = req
        .paths
        .iter()
        .map(|p| LockResultDto {
            path: p.clone(),
            status: if released.contains(p) { "released" } else { "not_owned" }.into(),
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
    let vault_id = resolve_vault(&state, &req.vault_id)?;
    let ttl = req.ttl_secs.unwrap_or(state.config.default_lease_ttl_secs);
    let device = req.device_id.clone().unwrap_or_default();
    let n = state
        .db
        .heartbeat(&vault_id, &req.paths, &auth.0.id, &device, ttl)
        .map_err(err)?;
    Ok(Json(serde_json::json!({ "refreshed": n })))
}

pub async fn list_locks(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<LocksQuery>,
) -> Result<Json<Vec<LockInfoDto>>, (StatusCode, String)> {
    let vault_id = resolve_vault(&state, &q.vault_id)?;
    let paths: Option<Vec<String>> = q.paths.map(|s| {
        s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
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
        return Err((StatusCode::FORBIDDEN, "admin force-unlock disabled or not permitted".into()));
    }
    let vault_id = resolve_vault(&state, &req.vault_id)?;
    let existed = state.db.force_release(&vault_id, &req.path).map_err(err)?;
    if existed {
        notify(&state, &vault_id);
    }
    tracing::warn!(user = %auth.0.username, path = %req.path, reason = %req.reason, "force unlock");
    Ok(Json(serde_json::json!({ "released": existed })))
}

// ---------- embedded web UI ----------

async fn web_index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}
async fn web_app_js() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/app.js"))
}
async fn web_style_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/style.css"))
}
async fn web_logo_png() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png")], include_bytes!("../../../assets/midnight-pdm-256.png"))
}

// ---------- update check (GitHub releases proxy) ----------

/// Latest GitHub release for the configured repo, cached ~5 minutes.
/// Returns { tag, url, published_at, assets: [{name, url, size}] }.
pub async fn update_latest(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let repo = state.config.update_github_repo.trim().to_string();
    if repo.is_empty() {
        return Err((StatusCode::NOT_FOUND, "update checks disabled".into()));
    }
    {
        let cache = state.update_cache.lock().unwrap();
        if let Some((ts, v)) = cache.as_ref() {
            if ts.elapsed() < std::time::Duration::from_secs(300) {
                return Ok(Json(v.clone()));
            }
        }
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("midnight-pdm-server")
        .build()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("github: {e}")))?;
    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("github returned {}", resp.status()),
        ));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("github json: {e}")))?;
    let out = serde_json::json!({
        "tag": body.get("tag_name").cloned().unwrap_or_default(),
        "url": body.get("html_url").cloned().unwrap_or_default(),
        "published_at": body.get("published_at").cloned().unwrap_or_default(),
        "assets": body.get("assets").cloned().unwrap_or_default(),
    });
    *state.update_cache.lock().unwrap() = Some((std::time::Instant::now(), out.clone()));
    Ok(Json(out))
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(web_index))
        .route("/ui", get(web_index))
        .route("/ui/app.js", get(web_app_js))
        .route("/ui/style.css", get(web_style_css))
        .route("/ui/logo.png", get(web_logo_png))
        .route("/api/v1/ping", get(ping))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/set_password", post(set_password))
        .route("/api/v1/auth/session", post(create_session_token))
        .route("/api/v1/update/latest", get(update_latest))
        .route("/api/v1/vaults", get(list_vaults).post(create_vault))
        .route("/api/v1/admin/users", get(list_users).post(create_user))
        .route("/api/v1/chunks/missing", post(missing_chunks))
        .route("/api/v1/chunks/{hash}", put(put_chunk).get(get_chunk))
        .route("/api/v1/manifests/commit", post(commit_manifest))
        .route("/api/v1/files", get(list_files).delete(delete_file))
        .route("/api/v1/versions", get(file_versions))
        .route("/api/v1/manifests", get(get_manifest))
        .route("/api/v1/changes", get(changes))
        .route("/api/v1/changes/stream", get(changes_stream))
        .route("/api/v1/locks/acquire", post(acquire_locks))
        .route("/api/v1/locks/release", post(release_locks))
        .route("/api/v1/locks/heartbeat", post(heartbeat_locks))
        .route("/api/v1/locks", get(list_locks))
        .route("/api/v1/locks/force", post(force_unlock))
        .with_state(state)
}
