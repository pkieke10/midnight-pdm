//! PdmApp actions: wizard, vault ops, update flow, daemon spawn.

use super::ipc_client::*;
use super::PdmApp;
use crate::update;
use crate::UiMsg;
use std::path::{Path, PathBuf};

impl PdmApp {
    pub(crate) fn wizard_authenticate(&mut self) {
        if self.wiz_busy {
            return;
        }
        let server = self.wiz_server_base();
        let user = self.wiz_user.trim().to_string();
        let pass = self.wiz_pass.clone();
        let token = self.wiz_token.trim().to_string();
        if server.is_empty() || user.is_empty() {
            self.status_msg = "server URL and username required".into();
            return;
        }
        if token.is_empty() && pass.is_empty() {
            self.status_msg = "enter a password or API token".into();
            return;
        }
        self.wiz_busy = true;
        let tx = self.inbox_tx.clone();
        spawn_http(tx, move || {
            let base = format!("{server}/api/v1");
            if !token.is_empty() {
                // API token: verify it works by listing vaults.
                return match api_json("GET", &format!("{base}/vaults"), Some(&token), None) {
                    Ok(_) => UiMsg::Authed { token },
                    Err(e) => UiMsg::Error(e),
                };
            }
            // Password login -> 30d session -> exchange for 10y device token.
            let r = (|| -> Result<String, String> {
                let login = api_json(
                    "POST",
                    &format!("{base}/auth/login"),
                    None,
                    Some(serde_json::json!({ "username": user, "password": pass })),
                )?;
                let session = login
                    .get("token")
                    .and_then(|t| t.as_str())
                    .ok_or("login did not return a session token")?;
                let sess = api_json(
                    "POST",
                    &format!("{base}/auth/session"),
                    Some(session),
                    Some(serde_json::json!({ "ttl_days": 3650 })),
                )?;
                sess.get("token")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
                    .ok_or_else(|| "session exchange failed".to_string())
            })();
            match r {
                Ok(t) => UiMsg::Authed { token: t },
                Err(e) => UiMsg::Error(e),
            }
        });
    }

    pub(crate) fn fetch_vaults(&mut self) {
        let server = self.wiz_server_base();
        let token = self.wiz_token.clone();
        if server.is_empty() || token.is_empty() {
            return;
        }
        let tx = self.inbox_tx.clone();
        spawn_http(tx, move || {
            let base = format!("{server}/api/v1");
            match api_json("GET", &format!("{base}/vaults"), Some(&token), None) {
                Ok(v) => {
                    let list: Vec<(String, String)> = v
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|o| {
                                    Some((
                                        o.get("id")?.as_str()?.to_string(),
                                        o.get("name")?.as_str()?.to_string(),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    UiMsg::Vaults(list)
                }
                Err(e) => UiMsg::Error(e),
            }
        });
    }

    pub(crate) fn create_vault(&mut self) {
        let server = self.wiz_server_base();
        let token = self.wiz_token.clone();
        let name = self.wiz_new_vault.trim().to_string();
        if name.is_empty() {
            self.status_msg = "enter a vault name".into();
            return;
        }
        self.wiz_busy = true;
        let tx = self.inbox_tx.clone();
        spawn_http(tx, move || {
            let base = format!("{server}/api/v1");
            match api_json(
                "POST",
                &format!("{base}/vaults"),
                Some(&token),
                Some(serde_json::json!({ "name": name })),
            ) {
                Ok(v) => UiMsg::VaultCreated {
                    id: v
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: v
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                },
                Err(e) => UiMsg::Error(e),
            }
        });
    }

    pub(crate) fn selected_vault_id(&self) -> Option<String> {
        self.wiz_vaults
            .get(self.wiz_vault_sel)
            .map(|(id, _)| id.clone())
    }

    // ---------- auto-updater ----------

    pub(crate) fn check_updates(&mut self) {
        let server = self.cfg.server_url.trim_end_matches('/').to_string();
        let token = self.cfg.token.clone();
        if server.is_empty() || token.is_empty() {
            self.update_msg = "not configured".into();
            return;
        }
        self.update_msg = "checking…".into();
        let tx = self.inbox_tx.clone();
        spawn_http(tx, move || {
            match api_json(
                "GET",
                &format!("{server}/api/v1/update/latest"),
                Some(&token),
                None,
            ) {
                Ok(v) => UiMsg::UpdateCheck(v),
                Err(e) => UiMsg::Error(format!("update check: {e}")),
            }
        });
    }

    /// Download the platform package, then apply_update() takes over.
    pub(crate) fn start_update_download(&mut self) {
        let Some((url, tag)) = self.update_dl.clone() else {
            return;
        };
        self.update_msg = format!("downloading {tag}…");
        let tx = self.inbox_tx.clone();
        let fname = if cfg!(windows) {
            "pdm-update.zip"
        } else {
            "pdm-update.tar.gz"
        };
        let dest = std::env::temp_dir()
            .join(format!("pdm-{}", std::process::id()))
            .join(fname);
        let dest2 = dest.clone();
        spawn_http(tx, move || {
            let r = (|| -> Result<PathBuf, String> {
                if let Some(p) = dest2.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                update::download(&url, &dest2).map_err(|e| e.to_string())?;
                Ok(dest2.clone())
            })();
            match r {
                Ok(p) => UiMsg::UpdateFile { path: p, tag },
                Err(e) => UiMsg::Error(format!("download: {e}")),
            }
        });
    }

    /// Package downloaded: write apply script, spawn it, and exit so the
    /// script can replace our binaries and relaunch everything.
    pub(crate) fn apply_update(&mut self, pkg: &Path, tag: &str) {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.update_msg = format!("update failed: {e}");
                return;
            }
        };
        let Some(exe_dir) = exe.parent().map(|p| p.to_path_buf()) else {
            self.update_msg = "update failed: no exe dir".into();
            return;
        };
        let work = std::env::temp_dir()
            .join(format!("pdm-{}", std::process::id()))
            .join("apply");
        let pid = std::process::id();
        match update::write_apply_script(pkg, &work, &exe_dir, pid)
            .and_then(|s| update::spawn_apply(&s).map(|_| s))
        {
            Ok(_) => {
                self.update_msg = format!("installing {tag} — restarting…");
                // give the UI a moment to paint, then exit for the swap
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    std::process::exit(0);
                });
            }
            Err(e) => self.update_msg = format!("update failed: {e}"),
        }
    }

    /// Spawn pdm-daemon next to this exe if it isn't running (throttled).
    /// Covers fresh installs where nothing has launched the daemon yet.
    pub(crate) fn maybe_spawn_daemon(&mut self) {
        if self.daemon_seen || self.last_daemon_spawn.elapsed() < std::time::Duration::from_secs(15)
        {
            return;
        }
        self.last_daemon_spawn = std::time::Instant::now();
        let name = if cfg!(windows) {
            "pdm-daemon.exe"
        } else {
            "pdm-daemon"
        };
        let Some(exe) = std::env::current_exe().ok().map(|p| p.with_file_name(name)) else {
            return;
        };
        if !exe.exists() {
            return;
        }
        let mut cmd = std::process::Command::new(exe);
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        match cmd.spawn() {
            Ok(_) => {
                self.status_msg = "starting pdm-daemon…".into();
            }
            Err(e) => self.status_msg = format!("daemon start failed: {e}"),
        }
    }
}
