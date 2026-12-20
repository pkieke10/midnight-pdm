//! Request/response DTOs for the REST API.

use serde::{Deserialize, Serialize};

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
    pub vault_id: Option<String>,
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
    #[serde(default)]
    pub device_id: Option<String>,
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
