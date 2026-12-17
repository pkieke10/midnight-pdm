use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind_addr: String,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    pub tls_cert_path: Option<String>,
    pub tls_key_path: Option<String>,

    #[serde(default = "default_db_driver")]
    pub db_driver: String,
    pub sqlite_path: Option<PathBuf>,

    #[serde(default = "default_blob_backend")]
    pub blob_backend: String,
    pub local_blobs_dir: Option<PathBuf>,

    #[serde(default = "default_ttl")]
    pub default_lease_ttl_secs: i64,
    #[serde(default = "default_hb")]
    pub heartbeat_interval_secs: i64,
    #[serde(default = "default_true")]
    pub allow_admin_force_unlock: bool,

    #[serde(default)]
    pub backup_enabled: bool,
    #[serde(default = "default_backup_interval")]
    pub backup_interval_minutes: u64,
    pub backup_destination_dir: Option<PathBuf>,
    #[serde(default = "default_retain")]
    pub retain_snapshots: usize,

    /// GitHub repo ("owner/name") used by /api/v1/update/latest. Empty disables.
    /// Env override: PDM_UPDATE_REPO.
    #[serde(default)]
    pub update_github_repo: String,
}

fn default_bind() -> String {
    "0.0.0.0:8443".into()
}
fn default_data_dir() -> PathBuf {
    std::env::var("PDM_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("./pdm-data"))
}
fn default_db_driver() -> String {
    "sqlite".into()
}
fn default_blob_backend() -> String {
    "local".into()
}
fn default_ttl() -> i64 {
    7200
}
fn default_hb() -> i64 {
    60
}
fn default_true() -> bool {
    true
}
fn default_backup_interval() -> u64 {
    60
}
fn default_retain() -> usize {
    168
}

#[derive(Debug, Deserialize)]
struct FileConfig {
    server: Option<ServerSection>,
    database: Option<DbSection>,
    storage: Option<StorageSection>,
    locks: Option<LocksSection>,
    backup: Option<BackupSection>,
}

#[derive(Debug, Deserialize)]
struct ServerSection {
    bind_addr: Option<String>,
    data_dir: Option<PathBuf>,
    tls_cert_path: Option<String>,
    tls_key_path: Option<String>,
}
#[derive(Debug, Deserialize)]
struct DbSection {
    driver: Option<String>,
    sqlite_path: Option<PathBuf>,
}
#[derive(Debug, Deserialize)]
struct StorageSection {
    backend: Option<String>,
    local_blobs_dir: Option<PathBuf>,
}
#[derive(Debug, Deserialize)]
struct LocksSection {
    default_lease_ttl_secs: Option<i64>,
    heartbeat_interval_secs: Option<i64>,
    allow_admin_force_unlock: Option<bool>,
}
#[derive(Debug, Deserialize)]
struct BackupSection {
    enabled: Option<bool>,
    interval_minutes: Option<u64>,
    destination_dir: Option<PathBuf>,
    retain_snapshots: Option<usize>,
}

pub fn load(path: Option<&str>) -> anyhow::Result<ServerConfig> {
    let cfg = match path {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| anyhow::anyhow!("cannot read config {p}: {e}"))?;
            toml::from_str::<FileConfig>(&text)?
        }
        None => FileConfig {
            server: None,
            database: None,
            storage: None,
            locks: None,
            backup: None,
        },
    };

    let data_dir = cfg
        .server
        .as_ref()
        .and_then(|s| s.data_dir.clone())
        .unwrap_or_else(default_data_dir);

    Ok(ServerConfig {
        bind_addr: cfg
            .server
            .as_ref()
            .and_then(|s| s.bind_addr.clone())
            .unwrap_or_else(default_bind),
        data_dir,
        tls_cert_path: cfg.server.as_ref().and_then(|s| s.tls_cert_path.clone()),
        tls_key_path: cfg.server.as_ref().and_then(|s| s.tls_key_path.clone()),
        db_driver: cfg
            .database
            .as_ref()
            .and_then(|d| d.driver.clone())
            .unwrap_or_else(default_db_driver),
        sqlite_path: cfg.database.as_ref().and_then(|d| d.sqlite_path.clone()),
        blob_backend: cfg
            .storage
            .as_ref()
            .and_then(|s| s.backend.clone())
            .unwrap_or_else(default_blob_backend),
        local_blobs_dir: cfg.storage.as_ref().and_then(|s| s.local_blobs_dir.clone()),
        default_lease_ttl_secs: cfg
            .locks
            .as_ref()
            .and_then(|l| l.default_lease_ttl_secs)
            .unwrap_or_else(default_ttl),
        heartbeat_interval_secs: cfg
            .locks
            .as_ref()
            .and_then(|l| l.heartbeat_interval_secs)
            .unwrap_or_else(default_hb),
        allow_admin_force_unlock: cfg
            .locks
            .as_ref()
            .and_then(|l| l.allow_admin_force_unlock)
            .unwrap_or_else(default_true),
        backup_enabled: cfg.backup.as_ref().and_then(|b| b.enabled).unwrap_or(false),
        backup_interval_minutes: cfg
            .backup
            .as_ref()
            .and_then(|b| b.interval_minutes)
            .unwrap_or_else(default_backup_interval),
        backup_destination_dir: cfg
            .backup
            .as_ref()
            .and_then(|b| b.destination_dir.clone()),
        retain_snapshots: cfg
            .backup
            .as_ref()
            .and_then(|b| b.retain_snapshots)
            .unwrap_or_else(default_retain),
        update_github_repo: std::env::var("PDM_UPDATE_REPO")
            .unwrap_or_else(|_| "pkieke10/midnight-pdm".into()),
    })
}

impl ServerConfig {
    pub fn resolved_sqlite_path(&self) -> PathBuf {
        self.sqlite_path
            .clone()
            .unwrap_or_else(|| self.data_dir.join("pdm.db"))
    }
    pub fn resolved_blobs_dir(&self) -> PathBuf {
        self.local_blobs_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("blobs"))
    }
    pub fn manifests_dir(&self) -> PathBuf {
        self.data_dir.join("manifests")
    }
}
