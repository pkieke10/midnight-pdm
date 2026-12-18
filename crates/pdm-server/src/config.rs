use serde::Deserialize;
use std::path::PathBuf;

/// Server configuration loaded from a TOML file (see `deploy/server.toml`).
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

/// Load server config from `path`, or built-in defaults when `None`.
pub fn load(path: Option<&str>) -> anyhow::Result<ServerConfig> {
    match path {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| anyhow::anyhow!("cannot read config {p}: {e}"))?;
            parse(&text)
        }
        None => parse(""),
    }
}

/// Parse server config from TOML text. Missing sections/keys fall back to
/// defaults; an empty string yields a valid default configuration.
pub fn parse(text: &str) -> anyhow::Result<ServerConfig> {
    let cfg = toml::from_str::<FileConfig>(text)?;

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
        backup_destination_dir: cfg.backup.as_ref().and_then(|b| b.destination_dir.clone()),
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
    /// Path to the SQLite database (explicit `sqlite_path` or `<data_dir>/pdm.db`).
    pub fn resolved_sqlite_path(&self) -> PathBuf {
        self.sqlite_path
            .clone()
            .unwrap_or_else(|| self.data_dir.join("pdm.db"))
    }
    /// Directory holding CAS chunks (explicit `local_blobs_dir` or `<data_dir>/blobs`).
    pub fn resolved_blobs_dir(&self) -> PathBuf {
        self.local_blobs_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("blobs"))
    }
    /// Directory holding manifest JSON files under `data_dir`.
    pub fn manifests_dir(&self) -> PathBuf {
        self.data_dir.join("manifests")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_uses_defaults() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.bind_addr, "0.0.0.0:8443");
        assert_eq!(cfg.db_driver, "sqlite");
        assert_eq!(cfg.blob_backend, "local");
        assert_eq!(cfg.default_lease_ttl_secs, 7200);
        assert_eq!(cfg.heartbeat_interval_secs, 60);
        assert!(cfg.allow_admin_force_unlock);
        assert!(!cfg.backup_enabled);
        assert_eq!(cfg.backup_interval_minutes, 60);
        assert_eq!(cfg.retain_snapshots, 168);
        assert_eq!(cfg.resolved_sqlite_path(), cfg.data_dir.join("pdm.db"));
        assert_eq!(cfg.resolved_blobs_dir(), cfg.data_dir.join("blobs"));
        assert_eq!(cfg.manifests_dir(), cfg.data_dir.join("manifests"));
    }

    #[test]
    fn full_config_overrides_every_section() {
        let cfg = parse(
            r#"
[server]
bind_addr = "127.0.0.1:9000"
data_dir = "/srv/pdm"
tls_cert_path = "/cert.pem"
tls_key_path = "/key.pem"

[database]
driver = "sqlite"
sqlite_path = "/srv/db/pdm.db"

[storage]
backend = "local"
local_blobs_dir = "/srv/blobs"

[locks]
default_lease_ttl_secs = 1800
heartbeat_interval_secs = 30
allow_admin_force_unlock = false

[backup]
enabled = true
interval_minutes = 15
destination_dir = "/srv/backups"
retain_snapshots = 7
"#,
        )
        .unwrap();
        assert_eq!(cfg.bind_addr, "127.0.0.1:9000");
        assert_eq!(cfg.data_dir, PathBuf::from("/srv/pdm"));
        assert_eq!(cfg.tls_cert_path.as_deref(), Some("/cert.pem"));
        assert_eq!(cfg.tls_key_path.as_deref(), Some("/key.pem"));
        assert_eq!(cfg.resolved_sqlite_path(), PathBuf::from("/srv/db/pdm.db"));
        assert_eq!(cfg.resolved_blobs_dir(), PathBuf::from("/srv/blobs"));
        assert_eq!(cfg.default_lease_ttl_secs, 1800);
        assert_eq!(cfg.heartbeat_interval_secs, 30);
        assert!(!cfg.allow_admin_force_unlock);
        assert!(cfg.backup_enabled);
        assert_eq!(cfg.backup_interval_minutes, 15);
        assert_eq!(
            cfg.backup_destination_dir,
            Some(PathBuf::from("/srv/backups"))
        );
        assert_eq!(cfg.retain_snapshots, 7);
    }

    #[test]
    fn invalid_toml_is_rejected() {
        assert!(parse("not = [valid").is_err());
    }

    #[test]
    fn load_missing_file_errors() {
        let err = load(Some("/definitely/not/a/config.toml")).unwrap_err();
        assert!(err.to_string().contains("cannot read config"));
    }
}
