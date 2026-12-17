use pdm_core::chunker::ChunkerConfig;
use pdm_core::ignore::default_ignore_patterns;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct ClientConfig {
    /// e.g. https://pdm.internal.lan:8443 or http://127.0.0.1:8443
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub device_id: String,
    /// Absolute path to the local vault directory users browse/edit.
    #[serde(default)]
    pub vault_path: PathBuf,
    /// Vault name or id on the server (default "main").
    #[serde(default = "default_vault")]
    pub vault_id: String,

    #[serde(default = "default_debounce")]
    pub debounce_ms: u64,
    #[serde(default = "default_sync_interval")]
    pub sync_interval_secs: u64,
    #[serde(default = "default_lease_ttl")]
    pub lock_ttl_secs: u64,

    #[serde(default)]
    pub ignore_patterns: Vec<String>,
    #[serde(default)]
    pub auto_lock_extensions: Vec<String>,

    #[serde(default)]
    pub chunker: Option<ChunkerSection>,
}

fn default_vault() -> String {
    "main".into()
}
fn default_sync_interval() -> u64 {
    15
}
fn default_lease_ttl() -> u64 {
    7200
}
fn default_debounce() -> u64 {
    1000
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct ChunkerSection {
    pub min_bytes: Option<usize>,
    pub avg_bytes: Option<usize>,
    pub max_bytes: Option<usize>,
}

impl ClientConfig {
    pub fn chunker_config(&self) -> ChunkerConfig {
        let d = ChunkerConfig::default();
        match &self.chunker {
            Some(c) => ChunkerConfig {
                min_bytes: c.min_bytes.unwrap_or(d.min_bytes),
                avg_bytes: c.avg_bytes.unwrap_or(d.avg_bytes),
                max_bytes: c.max_bytes.unwrap_or(d.max_bytes),
            },
            None => d,
        }
    }

    pub fn effective_ignore_patterns(&self) -> Vec<String> {
        let mut v: Vec<String> = default_ignore_patterns()
            .iter()
            .map(|s| s.to_string())
            .collect();
        v.extend(self.ignore_patterns.iter().cloned());
        v
    }
}

/// Platform config directory for client.toml.
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("pdm")
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join(".config"))
                    .unwrap_or_else(|_| PathBuf::from("."))
            })
            .join("pdm")
    }
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("client.toml")
}

/// Daemon state/cache dirs (not user config).
pub fn state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("pdm")
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join(".local/share"))
                    .unwrap_or_else(|_| PathBuf::from("."))
            })
            .join("pdm")
    }
}

impl ClientConfig {
    /// Load client.toml; returns default-empty config if missing so the UI
    /// can run the first-run wizard.
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self {
                server_url: String::new(),
                token: String::new(),
                username: String::new(),
                device_id: String::new(),
                vault_path: PathBuf::new(),
                vault_id: default_vault(),
                debounce_ms: default_debounce(),
                sync_interval_secs: default_sync_interval(),
                lock_ttl_secs: default_lease_ttl(),
                ignore_patterns: vec![],
                auto_lock_extensions: vec![],
                chunker: None,
            });
        }
        let text = std::fs::read_to_string(path)?;
        let mut cfg: Self = toml::from_str(&text)?;
        if cfg.device_id.is_empty() {
            cfg.device_id = default_device_id();
        }
        Ok(cfg)
    }

    #[allow(dead_code)] // API completeness; CLI writes config itself
    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn is_configured(&self) -> bool {
        !self.server_url.is_empty()
            && !self.token.is_empty()
            && !self.vault_path.as_os_str().is_empty()
    }
}

pub fn default_device_id() -> String {
    #[cfg(target_os = "windows")]
    {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windows-pc".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let host = std::fs::read_to_string("/etc/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_else(|| "linux-host".into());
        format!("{}-{}", whoami_username(), host)
    }
}

fn whoami_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".into())
}
