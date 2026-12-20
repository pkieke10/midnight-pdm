//! Client config (mirrors pdm-daemon `client.toml`) and desktop preferences.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

impl Default for ClientCfg {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            token: String::new(),
            username: String::new(),
            device_id: String::new(),
            vault_path: PathBuf::new(),
            vault_id: default_vault(),
            auto_lock_extensions: Vec::new(),
            ignore_patterns: Vec::new(),
        }
    }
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

/// Parse TOML into a client config; malformed text or missing keys fall back
/// to defaults field by field (an unreadable config must not block startup).
pub(crate) fn parse_cfg(text: &str) -> ClientCfg {
    toml::from_str(text).unwrap_or_default()
}

/// Load config from an explicit path (used by tests and `load_cfg`).
pub(crate) fn load_cfg_from(path: &Path) -> ClientCfg {
    std::fs::read_to_string(path)
        .map(|t| parse_cfg(&t))
        .unwrap_or_default()
}

pub(crate) fn load_cfg() -> ClientCfg {
    load_cfg_from(&config_path())
}

/// Persist config atomically enough for a small file: create parent dirs,
/// serialize pretty TOML, then write.
pub(crate) fn save_cfg_to(path: &Path, c: &ClientCfg) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, toml::to_string_pretty(c)?)?;
    Ok(())
}

pub(crate) fn save_cfg(c: &ClientCfg) -> anyhow::Result<()> {
    save_cfg_to(&config_path(), c)
}

fn appearance_path() -> PathBuf {
    config_path().with_file_name("appearance")
}

pub(crate) fn load_light_mode() -> bool {
    std::fs::read_to_string(appearance_path()).is_ok_and(|value| value.trim() == "light")
}

pub(crate) fn save_light_mode(light_mode: bool) -> io::Result<()> {
    let path = appearance_path();
    let dir = path
        .parent()
        .expect("appearance file is in the config directory");
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(file, "{}", if light_mode { "light" } else { "dark" })?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_toml_uses_defaults() {
        let cfg = parse_cfg("");
        assert_eq!(cfg.vault_id, "main");
        assert!(cfg.server_url.is_empty());
        assert!(cfg.token.is_empty());
        assert!(cfg.vault_path.as_os_str().is_empty());
        assert!(cfg.auto_lock_extensions.is_empty());
        assert_eq!(cfg, ClientCfg::default());
    }

    #[test]
    fn invalid_toml_falls_back_to_defaults() {
        assert_eq!(parse_cfg("not = [toml"), ClientCfg::default());
    }

    #[test]
    fn save_and_load_roundtrip_creates_parent_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested/pdm/client.toml");
        let cfg = ClientCfg {
            server_url: "https://pdm.example:8443".into(),
            token: "secret-token".into(),
            username: "jdoe".into(),
            device_id: "dev-1".into(),
            vault_path: PathBuf::from("/home/jdoe/CAD Vault"),
            vault_id: "vault-42".into(),
            auto_lock_extensions: vec![".sldprt".into(), ".sldasm".into()],
            ignore_patterns: vec!["*.tmp".into()],
        };
        save_cfg_to(&path, &cfg).unwrap();
        assert_eq!(load_cfg_from(&path), cfg);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("server_url = \"https://pdm.example:8443\""));
    }

    #[test]
    fn missing_file_uses_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            load_cfg_from(&tmp.path().join("absent/client.toml")),
            ClientCfg::default()
        );
    }

    #[test]
    fn partial_toml_keeps_default_vault_id() {
        let cfg = parse_cfg("server_url = \"http://localhost:8443\"\nusername = \"a\"");
        assert_eq!(cfg.vault_id, "main");
        assert_eq!(cfg.server_url, "http://localhost:8443");
        assert_eq!(cfg.username, "a");
    }
}
