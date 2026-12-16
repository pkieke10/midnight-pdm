use serde::{Deserialize, Serialize};

/// Sync state of a vault file as tracked by the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SyncState {
    Synced,
    LocalModified,
    Syncing,
    Conflict,
    LockedOther,
    Error,
    /// Not yet known to the daemon / not under vault management.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileStatusDto {
    pub path: String,
    pub sync_state: SyncState,
    pub version: u64,
    pub locked_by_user: Option<String>,
    pub locked_by_device: Option<String>,
    pub lock_expires_at: Option<i64>,
    pub is_locked_by_me: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockStatus {
    Granted,
    Conflict,
    Released,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockResultDto {
    pub path: String,
    pub status: LockStatus,
    pub locked_by: Option<String>,
    pub expires_at: Option<i64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockBatchResult {
    pub results: Vec<LockResultDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnlockBatchResult {
    pub results: Vec<LockResultDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncSummaryDto {
    pub committed: usize,
    pub downloaded: usize,
    pub conflicts: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationResult {
    pub ok: bool,
    pub message: String,
}

impl OperationResult {
    pub fn ok(msg: impl Into<String>) -> Self {
        Self { ok: true, message: msg.into() }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self { ok: false, message: msg.into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntryDto {
    pub version: u64,
    pub manifest_hash: String,
    pub file_size: u64,
    pub file_hash: String,
    pub author: String,
    pub device_id: String,
    pub comment: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusDto {
    pub running: bool,
    pub vault_path: Option<String>,
    pub server_url: Option<String>,
    pub username: Option<String>,
    pub device_id: Option<String>,
    pub pending_actions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Request {
    GetFileStatuses { paths: Vec<String> },
    GetAllStatuses,
    LockFiles { paths: Vec<String>, ttl_secs: Option<u64> },
    UnlockFiles { paths: Vec<String>, commit_if_dirty: bool },
    SyncNow { paths: Option<Vec<String>> },
    ForceUnlock { path: String, reason: String },
    GetVersionHistory { path: String },
    RestoreVersion { path: String, version: u64 },
    GetDaemonStatus,
    /// Reload client.toml and restart the daemon process (applies new settings).
    ReloadConfig,
    /// Ask daemon to shut down gracefully.
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Response {
    FileStatuses(Vec<FileStatusDto>),
    LockBatch(LockBatchResult),
    UnlockBatch(UnlockBatchResult),
    SyncSummary(SyncSummaryDto),
    OperationResult(OperationResult),
    VersionHistory(Vec<VersionEntryDto>),
    DaemonStatus(DaemonStatusDto),
    Ack,
}

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("daemon is not running")]
    NotRunning,
}
