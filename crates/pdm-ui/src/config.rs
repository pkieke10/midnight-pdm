//! Client config (mirrors pdm-daemon client.toml).

use std::path::PathBuf;

// ---------- config (mirrors pdm-daemon client.toml) ----------

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ClientCfg {
    #[serde(default)]
    pub(crate) server_url: String,
    #[serde(default)]
    pub(crate) token: String,
    #[serde(default)]
    pub(crate) username: String,
    #[serde(default)]
    pub(crate) device_id: String,
    #[serde(default)]
    pub(crate) vault_path: PathBuf,
    #[serde(default = "default_vault")]
    pub(crate) vault_id: String,
    #[serde(default)]
    pub(crate) auto_lock_extensions: Vec<String>,
    #[serde(default)]
    pub(crate) ignore_patterns: Vec<String>,
}

pub(crate) fn default_vault() -> String {
    "main".into()
}

pub(crate) fn config_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("pdm/client.toml")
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
            .join("pdm/client.toml")
    }
}

pub(crate) fn load_cfg() -> ClientCfg {
    let p = config_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

pub(crate) fn save_cfg(c: &ClientCfg) -> anyhow::Result<()> {
    let p = config_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, toml::to_string_pretty(c)?)?;
    Ok(())
}
