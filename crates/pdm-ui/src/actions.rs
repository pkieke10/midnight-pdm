//! PdmApp actions: wizard, vault ops, update flow, daemon spawn.

use super::ipc_client::*;
use super::PdmApp;
use crate::update;
use crate::UiMsg;
use std::path::{Path, PathBuf};

/// Normalize a user-entered server URL: trim whitespace and trailing slashes.
pub(crate) fn server_base(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

/// Extract `(id, name)` vault entries from a `GET /vaults` JSON array.
/// Malformed entries are skipped rather than aborting the whole list.
pub(crate) fn parse_vault_list(v: &serde_json::Value) -> Vec<(String, String)> {
    v.as_array()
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
        .unwrap_or_default()
}

/// Validate wizard sign-in fields before spawning network work.
pub(crate) fn validate_auth_inputs(
    server: &str,
    user: &str,
    token: &str,
    pass: &str,
) -> Result<(), &'static str> {
    if server.is_empty() || user.is_empty() {
        return Err("server URL and username required");
    }
    if token.is_empty() && pass.is_empty() {
        return Err("enter a password or API token");
    }
    Ok(())
}

impl PdmApp {
    pub(crate) fn open_deletion_request(&mut self, path: slint::SharedString) {
        self.ui.set_deletion_path(path);
        self.ui.set_deletion_reason("".into());
        self.ui.set_deletion_pending(false);
        self.load_or_submit_deletion_request(false);
    }

    pub(crate) fn submit_deletion_request(&mut self) {
        if !self.ui.get_deletion_busy() && !self.ui.get_deletion_pending() {
            self.load_or_submit_deletion_request(true);
        }
    }

    fn load_or_submit_deletion_request(&mut self, submit: bool) {
        let path = self.ui.get_deletion_path().to_string();
        let reason = self.ui.get_deletion_reason();
        let reason = reason.trim().to_owned();
        let server = server_base(&self.cfg.server_url);
        let token = self.cfg.token.clone();
        let vault = self.cfg.vault_id.clone();
        let current_version = self
            .statuses
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.version);
        if path.is_empty() || server.is_empty() || token.is_empty() {
            self.ui
                .set_deletion_message("Configure a server and vault in Setup.".into());
            return;
        }
        self.ui.set_deletion_busy(true);
        self.ui.set_deletion_message(
            if submit {
                "Submitting request…"
            } else {
                "Checking request status…"
            }
            .into(),
        );
        spawn_http(self.inbox_tx.clone(), move || {
            let result = (|| {
                let endpoint = format!("{server}/api/v1/files/deletion-requests");
                if submit {
                    let request = api_json(
                        "POST",
                        &endpoint,
                        Some(&token),
                        Some(
                            serde_json::json!({ "vault_id": vault, "path": path, "reason": reason }),
                        ),
                    )?;
                    let version = request["version"]
                        .as_u64()
                        .ok_or("Invalid deletion request response")?;
                    return Ok((
                        format!("Request for v{version} submitted and pending approval."),
                        true,
                    ));
                }
                let mut url = reqwest::Url::parse(&endpoint).map_err(|e| e.to_string())?;
                url.query_pairs_mut().append_pair("vault_id", &vault);
                let requests = api_json("GET", url.as_str(), Some(&token), None)?;
                let requests = requests.as_array().ok_or("Invalid deletion request list")?;
                let latest = requests
                    .iter()
                    .filter(|request| request["rel_path"].as_str() == Some(&path))
                    .max_by_key(|request| {
                        (
                            request["version"].as_u64(),
                            request["created_at"].as_i64(),
                            request["status"].as_str() == Some("pending"),
                        )
                    });
                let Some(request) = latest else {
                    return Ok(("No deletion request for this file.".into(), false));
                };
                let version = request["version"]
                    .as_u64()
                    .ok_or("Invalid deletion request response")?;
                let (status, pending) = match request["status"].as_str() {
                    Some("pending") => ("pending approval", true),
                    Some("approved") => ("approved", false),
                    Some("rejected") => ("rejected", false),
                    _ => return Err("Unknown deletion request status".into()),
                };
                Ok((
                    format!("Request for v{version} is {status}."),
                    pending && current_version == Some(version),
                ))
            })();
            UiMsg::DeletionRequest { path, result }
        });
    }

    pub(crate) fn wizard_authenticate(&mut self) {
        if self.wiz_busy {
            return;
        }
        let server = self.wiz_server_base();
        let user = self.wiz_user.trim().to_string();
        let pass = self.wiz_pass.clone();
        let token = self.wiz_token.trim().to_string();
        if let Err(msg) = validate_auth_inputs(&server, &user, &token, &pass) {
            self.status_msg = msg.into();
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
                Ok(v) => UiMsg::Vaults(parse_vault_list(&v)),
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
        let server = server_base(&self.cfg.server_url);
        let token = self.cfg.token.clone();
        if server.is_empty() || token.is_empty() {
            self.update_msg = "not configured".into();
            self.dirty = true;
            return;
        }
        // Clear stale update info on new check
        self.update_info = None;
        self.update_dl = None;
        self.update_msg = "checking…".into();
        self.dirty = true;
        let tx = self.inbox_tx.clone();
        spawn_http(tx, move || {
            match api_json(
                "GET",
                &format!("{server}/api/v1/update/latest"),
                Some(&token),
                None,
            ) {
                Ok(v) => UiMsg::UpdateCheck(v),
                Err(e) => UiMsg::UpdateError(format!("update check: {e}")),
            }
        });
    }

    /// Download the platform package, then apply_update() takes over.
    pub(crate) fn start_update_download(&mut self) {
        let Some(info) = &self.update_info else {
            return;
        };
        // Pick the platform asset; if none matches, show an error in the dialog
        let Some(asset) = update::pick_asset(info) else {
            self.update_msg = "no matching platform asset for this release".into();
            self.dirty = true;
            return;
        };
        let tag = info.tag.clone();
        let url = asset.url.clone();
        self.update_dl = Some((url.clone(), tag.clone()));
        self.update_msg = format!("downloading {tag}…");
        self.dirty = true;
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
                Err(e) => UiMsg::UpdateError(format!("download: {e}")),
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
                self.update_dl = None;
                self.dirty = true;
                return;
            }
        };
        let Some(exe_dir) = exe.parent().map(|p| p.to_path_buf()) else {
            self.update_msg = "update failed: no exe dir".into();
            self.update_dl = None;
            self.dirty = true;
            return;
        };
        let work = std::env::temp_dir()
            .join(format!("pdm-{}", std::process::id()))
            .join("apply");
        let pid = std::process::id();
        match update::write_apply_script(pkg, &work, &exe_dir, pid) {
            Ok(script) => match update::spawn_apply(&script) {
                Ok(()) => {
                    // Windows keeps running executables locked. Ask the daemon
                    // to exit after the helper is ready to replace its files.
                    let _ = pdm_ipc::request(&pdm_ipc::proto::Request::Shutdown);
                    self.update_msg = format!("installing {tag} — restarting…");
                    self.update_dl = None;
                    self.dirty = true;
                    // give the UI a moment to paint, then exit for the swap
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(800));
                        std::process::exit(0);
                    });
                }
                Err(e) => {
                    self.update_msg = format!("update failed: {e}");
                    self.update_dl = None;
                    self.dirty = true;
                }
            },
            Err(e) => {
                self.update_msg = format!("update failed: {e}");
                self.update_dl = None;
                self.dirty = true;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_base_trims_whitespace_and_trailing_slashes() {
        assert_eq!(
            server_base(" https://pdm.lan:8443/// "),
            "https://pdm.lan:8443"
        );
        assert_eq!(
            server_base("http://127.0.0.1:8443"),
            "http://127.0.0.1:8443"
        );
        assert_eq!(server_base("   "), "");
    }

    #[test]
    fn vault_list_parsing_skips_malformed_entries() {
        let v = serde_json::json!([
            {"id": "v1", "name": "main"},
            {"id": "v2"},
            {"name": "orphan"},
            {"id": 3, "name": "wrong-type"},
            {"id": "v3", "name": "engineering"}
        ]);
        assert_eq!(
            parse_vault_list(&v),
            vec![
                ("v1".to_string(), "main".to_string()),
                ("v3".to_string(), "engineering".to_string())
            ]
        );
        assert!(parse_vault_list(&serde_json::json!({"objects": []})).is_empty());
        assert!(parse_vault_list(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn auth_input_validation_messages() {
        assert_eq!(
            validate_auth_inputs("", "user", "tok", ""),
            Err("server URL and username required")
        );
        assert_eq!(
            validate_auth_inputs("http://s", "", "tok", ""),
            Err("server URL and username required")
        );
        assert_eq!(
            validate_auth_inputs("http://s", "user", "", ""),
            Err("enter a password or API token")
        );
        assert_eq!(validate_auth_inputs("http://s", "user", "tok", ""), Ok(()));
        assert_eq!(validate_auth_inputs("http://s", "user", "", "pw"), Ok(()));
    }
}
