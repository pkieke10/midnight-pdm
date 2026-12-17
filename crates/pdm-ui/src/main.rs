//! Midnight PDM desktop UI (egui). Talks to pdm-daemon over local IPC only.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod update;

use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

mod actions;
mod config;
mod ipc_client;
#[cfg(windows)]
mod tray;

use config::{load_cfg, save_cfg, ClientCfg};
use ipc_client::{Ipc, UiMsg};
use pdm_ipc::proto::*;

// ---------- app ----------

struct PdmApp {
    ipc: Ipc,
    inbox: Receiver<UiMsg>,
    inbox_tx: Sender<UiMsg>,

    cfg: ClientCfg,
    statuses: Vec<FileStatusDto>,
    daemon: Option<DaemonStatusDto>,
    show_wizard: bool,
    show_history_for: Option<String>,
    versions: Vec<VersionEntryDto>,
    status_msg: String,
    filter: String,
    selected: Option<String>,
    // wizard fields
    wiz_server: String,
    wiz_token: String,
    wiz_pass: String,
    wiz_user: String,
    wiz_vault: String,
    wiz_exts: String,
    wiz_vaults: Vec<(String, String)>,
    wiz_vault_sel: usize,
    wiz_new_vault: String,
    wiz_authed: bool,
    wiz_busy: bool,
    last_refresh: std::time::Instant,
    /// Throttle for auto-spawning pdm-daemon when it isn't running.
    last_daemon_spawn: std::time::Instant,
    daemon_seen: bool,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
    /// Main window HWND, captured each frame for the tray thread.
    #[cfg(windows)]
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    // auto-updater
    update_info: Option<update::UpdateInfo>,
    update_dl: Option<(String, String)>, // (asset url, tag)
    update_msg: String,
}

impl PdmApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let (ipc, inbox, inbox_tx) = Ipc::spawn();
        let cfg = load_cfg();
        let configured = !cfg.server_url.is_empty()
            && !cfg.token.is_empty()
            && !cfg.vault_path.as_os_str().is_empty();
        // prefill wizard from existing config when re-opening Setup
        let (wiz_server, wiz_user, wiz_vault, wiz_exts, wiz_token) = if configured {
            (
                cfg.server_url.clone(),
                cfg.username.clone(),
                cfg.vault_path.display().to_string(),
                cfg.auto_lock_extensions.join(","),
                cfg.token.clone(),
            )
        } else {
            (
                String::new(),
                String::new(),
                String::new(),
                ".sldprt,.sldasm,.slddrw".into(),
                String::new(),
            )
        };
        #[cfg(windows)]
        let hwnd = std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0));
        #[cfg(windows)]
        let tray = tray::Tray::new(hwnd.clone());
        let mut app = Self {
            ipc,
            inbox,
            inbox_tx,
            show_wizard: !configured,
            cfg,
            statuses: vec![],
            daemon: None,
            show_history_for: None,
            versions: vec![],
            status_msg: String::new(),
            filter: String::new(),
            selected: None,
            wiz_server,
            wiz_token,
            wiz_pass: String::new(),
            wiz_user,
            wiz_vault,
            wiz_exts,
            wiz_vaults: vec![],
            wiz_vault_sel: 0,
            wiz_new_vault: String::new(),
            wiz_authed: configured,
            wiz_busy: false,
            last_refresh: std::time::Instant::now() - std::time::Duration::from_secs(60),
            last_daemon_spawn: std::time::Instant::now() - std::time::Duration::from_secs(60),
            daemon_seen: false,
            #[cfg(windows)]
            hwnd,
            #[cfg(windows)]
            tray,
            update_info: None,
            update_dl: None,
            update_msg: String::new(),
        };
        app.refresh_all();
        app
    }

    fn refresh_all(&mut self) {
        self.ipc.call(Request::GetAllStatuses);
        self.ipc.call(Request::GetDaemonStatus);
        self.last_refresh = std::time::Instant::now();
    }

    fn drain(&mut self) {
        while let Ok(msg) = self.inbox.try_recv() {
            match msg {
                UiMsg::Statuses(v) => self.statuses = v,
                UiMsg::DaemonStatus(s) => {
                    self.daemon_seen = s.running;
                    self.daemon = Some(s);
                }
                UiMsg::LockResult(b) => {
                    let granted = b
                        .results
                        .iter()
                        .filter(|r| matches!(r.status, LockStatus::Granted | LockStatus::Released))
                        .count();
                    let conflicts = b
                        .results
                        .iter()
                        .filter(|r| matches!(r.status, LockStatus::Conflict))
                        .count();
                    self.status_msg = format!("lock: {granted} ok, {conflicts} conflicts");
                    self.refresh_all();
                }
                UiMsg::UnlockResult(b) => {
                    self.status_msg = format!("unlock: {} done", b.results.len());
                    self.refresh_all();
                }
                UiMsg::SyncSummary(s) => {
                    self.status_msg = format!(
                        "sync: {} committed, {} conflicts, {} errors",
                        s.committed,
                        s.conflicts,
                        s.errors.len()
                    );
                    if !s.errors.is_empty() {
                        self.status_msg.push_str(&format!(" — {}", s.errors[0]));
                    }
                    self.refresh_all();
                }
                UiMsg::Versions(v) => self.versions = v,
                UiMsg::Authed { token } => {
                    self.wiz_token = token;
                    self.wiz_authed = true;
                    self.wiz_busy = false;
                    self.status_msg = "authenticated — select a vault".into();
                    self.fetch_vaults();
                }
                UiMsg::Vaults(v) => {
                    self.wiz_vaults = v;
                    self.wiz_vault_sel = 0;
                    self.wiz_busy = false;
                }
                UiMsg::VaultCreated { id, name } => {
                    self.wiz_vaults.push((id.clone(), name.clone()));
                    self.wiz_vault_sel = self.wiz_vaults.len() - 1;
                    self.wiz_busy = false;
                    self.status_msg = format!("vault '{name}' created");
                }
                UiMsg::UpdateCheck(v) => match update::parse_check(&v) {
                    Some(info) if update::is_newer(&info.tag, env!("CARGO_PKG_VERSION")) => {
                        self.update_info = Some(info);
                        self.update_msg = "update available".into();
                    }
                    Some(_) => self.update_msg = "up to date".into(),
                    None => self.update_msg = "update check failed".into(),
                },
                UiMsg::UpdateFile { path, tag } => {
                    self.apply_update(&path, &tag);
                }
                UiMsg::OpResult(r) => {
                    self.status_msg = if r.ok {
                        r.message.clone()
                    } else {
                        format!("error: {}", r.message)
                    };
                    self.refresh_all();
                }
                UiMsg::Error(e) => {
                    self.wiz_busy = false;
                    self.status_msg = format!("error: {e}");
                    if e.contains("reach") || e.contains("not running") || e.contains("daemon") {
                        self.maybe_spawn_daemon();
                    }
                }
            }
        }
    }

    fn selected_paths(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }

    // ---------- wizard helpers ----------

    fn wiz_server_base(&self) -> String {
        self.wiz_server.trim_end_matches('/').to_string()
    }
}

impl eframe::App for PdmApp {
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.drain();
        // Capture the native window handle for the tray thread.
        #[cfg(windows)]
        {
            use raw_window_handle::HasWindowHandle as _;
            if let Ok(h) = frame.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(w) = h.as_raw() {
                    use std::sync::atomic::Ordering;
                    self.hwnd.store(w.hwnd.get() as isize, Ordering::Relaxed);
                }
            }
        }
        // Close button hides to tray instead of quitting (Windows).
        #[cfg(windows)]
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if self.last_refresh.elapsed() > std::time::Duration::from_secs(10) {
            self.refresh_all();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(2));

        // ---------- top bar ----------
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Midnight PDM");
                if let Some(d) = &self.daemon {
                    ui.separator();
                    let conn = if d.running {
                        "● daemon"
                    } else {
                        "○ daemon"
                    };
                    ui.label(conn);
                    if let Some(v) = &d.vault_path {
                        ui.label(format!("vault: {v}"));
                    }
                    ui.label(format!("pending: {}", d.pending_actions));
                } else {
                    ui.separator();
                    ui.label("daemon unreachable");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Setup").clicked() {
                        self.show_wizard = true;
                    }
                    if ui.button("Sync Now").clicked() {
                        self.ipc.call(Request::SyncNow { paths: None });
                    }
                    if ui.button("Check for Updates").clicked() {
                        self.check_updates();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(&self.status_msg);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("filter paths…")
                            .desired_width(240.0),
                    );
                });
            });
        });

        // ---------- file table ----------
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut lock_clicked = false;
            let mut unlock_clicked = false;
            let mut hist_clicked = false;
            let mut row_lock: Option<String> = None;
            let mut row_unlock: Option<String> = None;
            let mut row_hist: Option<String> = None;
            let mut restore_clicked: Option<u64> = None;

            egui::ScrollArea::both()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    egui::Grid::new("files").striped(true).show(ui, |ui| {
                        ui.label("state");
                        ui.label("ver");
                        ui.label("lock");
                        ui.label("path");
                        ui.end_row();
                        let filter = self.filter.to_lowercase();
                        for s in self.statuses.clone() {
                            if !filter.is_empty() && !s.path.to_lowercase().contains(&filter) {
                                continue;
                            }
                            let state_icon = match s.sync_state {
                                SyncState::Synced => "✓",
                                SyncState::LocalModified => "●",
                                SyncState::Syncing => "↻",
                                SyncState::Conflict => "⚠",
                                SyncState::LockedOther => "🔒",
                                SyncState::Error => "✗",
                                SyncState::Unknown => "?",
                            };
                            ui.label(state_icon);
                            ui.label(s.version.to_string());
                            let lock_txt = if s.is_locked_by_me {
                                "me".to_string()
                            } else {
                                s.locked_by_user.clone().unwrap_or_default()
                            };
                            ui.label(lock_txt);
                            let resp = ui.selectable_label(
                                self.selected.as_deref() == Some(s.path.as_str()),
                                &s.path,
                            );
                            if resp.clicked() {
                                self.selected = Some(s.path.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Lock").clicked() {
                                    row_lock = Some(s.path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Unlock & Sync").clicked() {
                                    row_unlock = Some(s.path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("History").clicked() {
                                    row_hist = Some(s.path.clone());
                                    ui.close_menu();
                                }
                            });
                            ui.end_row();
                        }
                    });
                });

            ui.horizontal(|ui| {
                let sel = self.selected_paths();
                ui.add_enabled_ui(!sel.is_empty(), |ui| {
                    if ui.button("Lock").clicked() {
                        lock_clicked = true;
                    }
                    if ui.button("Unlock").clicked() {
                        unlock_clicked = true;
                    }
                    if ui.button("History").clicked() && self.selected.is_some() {
                        hist_clicked = true;
                    }
                });
                ui.weak(if sel.is_empty() {
                    "— select a file or right-click a row"
                } else {
                    ""
                });
                if !self.status_msg.is_empty() {
                    ui.separator();
                    ui.weak(&self.status_msg);
                }
            });

            if lock_clicked {
                let paths = self.selected_paths();
                self.ipc.call(Request::LockFiles {
                    paths,
                    ttl_secs: None,
                });
            }
            if unlock_clicked {
                let paths = self.selected_paths();
                self.ipc.call(Request::UnlockFiles {
                    paths,
                    commit_if_dirty: true,
                });
            }
            if hist_clicked {
                if let Some(p) = self.selected.clone() {
                    self.show_history_for = Some(p.clone());
                    self.ipc.call(Request::GetVersionHistory { path: p });
                }
            }
            // per-row context menu actions
            if let Some(p) = row_lock {
                self.ipc.call(Request::LockFiles {
                    paths: vec![p],
                    ttl_secs: None,
                });
            }
            if let Some(p) = row_unlock {
                self.ipc.call(Request::UnlockFiles {
                    paths: vec![p],
                    commit_if_dirty: true,
                });
            }
            if let Some(p) = row_hist {
                self.show_history_for = Some(p.clone());
                self.ipc.call(Request::GetVersionHistory { path: p });
            }

            // ---------- history popup ----------
            if let Some(path) = self.show_history_for.clone() {
                let mut open = true;
                egui::Window::new(format!("History: {path}"))
                    .open(&mut open)
                    .default_width(560.0)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .show(ui, |ui| {
                                for v in &self.versions {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("v{}", v.version));
                                        ui.label(format!("{} B", v.file_size));
                                        ui.label(&v.author);
                                        ui.label(&v.comment);
                                        if ui.small_button("Restore").clicked() {
                                            restore_clicked = Some(v.version);
                                        }
                                    });
                                }
                                if self.versions.is_empty() {
                                    ui.label("no versions / daemon offline");
                                }
                            });
                    });
                if !open {
                    self.show_history_for = None;
                    self.versions.clear();
                }
            }
            if let Some(v) = restore_clicked {
                if let Some(p) = self.show_history_for.clone() {
                    self.ipc.call(Request::RestoreVersion {
                        path: p,
                        version: v,
                    });
                }
            }
        });

        // ---------- update dialog ----------
        let upd_tag = self.update_info.as_ref().map(|i| i.tag.clone());
        let upd_url = self
            .update_info
            .as_ref()
            .map(|i| i.url.clone())
            .unwrap_or_default();
        let upd_asset = self
            .update_info
            .as_ref()
            .and_then(|i| update::pick_asset(i))
            .map(|a| a.url.clone());
        if upd_tag.is_some() || !self.update_msg.is_empty() {
            egui::Window::new("Software Update")
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 60.0])
                .show(ctx, |ui| {
                    if let Some(tag) = &upd_tag {
                        ui.label(format!(
                            "Version {tag} is available (you have {})",
                            env!("CARGO_PKG_VERSION")
                        ));
                        if !upd_url.is_empty() {
                            ui.hyperlink_to("release notes", upd_url.as_str());
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if self.update_dl.is_none() && ui.button("Download & Install").clicked()
                            {
                                if let Some(u) = upd_asset.clone() {
                                    self.update_dl = Some((u, tag.clone()));
                                }
                                self.start_update_download();
                            }
                            if self.update_dl.is_some() {
                                ui.spinner();
                            }
                            if ui.button("Later").clicked() {
                                self.update_info = None;
                                self.update_dl = None;
                                self.update_msg.clear();
                            }
                        });
                    }
                    if !self.update_msg.is_empty() {
                        ui.add_space(4.0);
                        ui.weak(&self.update_msg);
                    }
                });
        }

        // ---------- setup wizard ----------
        if self.show_wizard {
            let mut auth_clicked = false;
            let mut fetch_clicked = false;
            let mut create_clicked = false;
            let mut save_clicked = false;
            let mut close_clicked = false;
            egui::Window::new("Midnight PDM — Setup")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Connect this workstation to your pdm-server, pick a vault, choose a local folder.");
                    ui.add_space(8.0);

                    // --- server & account ---
                    egui::Grid::new("wiz_srv").num_columns(2).show(ui, |ui| {
                        ui.label("Server URL");
                        ui.add(egui::TextEdit::singleline(&mut self.wiz_server).hint_text("https://pdm.example.com:8443"));
                        ui.end_row();
                        ui.label("Username");
                        ui.text_edit_singleline(&mut self.wiz_user);
                        ui.end_row();
                        ui.label("Password");
                        ui.add(egui::TextEdit::singleline(&mut self.wiz_pass).password(true).hint_text("for web login"));
                        ui.end_row();
                        ui.label("— or API token —");
                        ui.add(egui::TextEdit::singleline(&mut self.wiz_token).password(true).hint_text("daemon/CLI token"));
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        let can_auth = !self.wiz_busy
                            && !self.wiz_server.trim().is_empty()
                            && !self.wiz_user.trim().is_empty()
                            && (!self.wiz_pass.is_empty() || !self.wiz_token.trim().is_empty());
                        if ui.add_enabled(can_auth, egui::Button::new("Sign in")).clicked() {
                            auth_clicked = true;
                        }
                        if self.wiz_authed {
                            ui.label("✓ authenticated");
                            if ui.button("Reload vaults").clicked() {
                                fetch_clicked = true;
                            }
                        }
                        if self.wiz_busy {
                            ui.spinner();
                            ui.weak("working…");
                        }
                    });
                    ui.add_space(6.0);

                    // --- vault selection ---
                    ui.label("Vault (stored on the server — pick one or create new):");
                    if self.wiz_vaults.is_empty() {
                        ui.weak("  sign in and load vaults to choose");
                    } else {
                        let names: Vec<String> = self.wiz_vaults.iter().map(|(_, n)| n.clone()).collect();
                        egui::ComboBox::from_id_salt("wiz_vault")
                            .selected_text(if self.wiz_vault_sel < names.len() { &names[self.wiz_vault_sel] } else { "—" })
                            .show_ui(ui, |ui| {
                                for (i, n) in names.iter().enumerate() {
                                    ui.selectable_value(&mut self.wiz_vault_sel, i, n);
                                }
                            });
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.wiz_new_vault).hint_text("new vault name").desired_width(180.0));
                        if ui.add_enabled(self.wiz_authed && !self.wiz_busy, egui::Button::new("Create vault")).clicked() {
                            create_clicked = true;
                        }
                    });
                    ui.add_space(6.0);

                    // --- local folder & options ---
                    egui::Grid::new("wiz_local").num_columns(2).show(ui, |ui| {
                        ui.label("Local vault folder");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.wiz_vault).hint_text("/path/to/local/folder"));
                            if ui.button("…").clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                    self.wiz_vault = p.display().to_string();
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("Auto-lock extensions");
                        ui.text_edit_singleline(&mut self.wiz_exts);
                        ui.end_row();
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let can_save = self.wiz_authed
                            && self.selected_vault_id().is_some()
                            && !self.wiz_vault.trim().is_empty();
                        if ui.add_enabled(can_save, egui::Button::new("Save & Start")).clicked() {
                            save_clicked = true;
                        }
                        if ui.button("Close").clicked() {
                            close_clicked = true;
                        }
                    });
                    if !self.wiz_authed {
                        ui.weak("Sign in first — the vault list comes from the server.");
                    }
                });

            if auth_clicked {
                self.wizard_authenticate();
            }
            if fetch_clicked {
                self.fetch_vaults();
            }
            if create_clicked {
                self.create_vault();
            }
            if save_clicked {
                let exts: Vec<String> = self
                    .wiz_exts
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                self.cfg.server_url = self.wiz_server_base();
                self.cfg.token = self.wiz_token.clone();
                self.cfg.username = self.wiz_user.clone();
                self.cfg.vault_path = PathBuf::from(&self.wiz_vault);
                self.cfg.vault_id = self.selected_vault_id().unwrap_or_else(|| "main".into());
                self.cfg.auto_lock_extensions = exts;
                if let Err(e) = save_cfg(&self.cfg) {
                    self.status_msg = format!("save failed: {e}");
                } else {
                    self.ipc.call(Request::ReloadConfig);
                    self.status_msg = "configuration saved — daemon restarting".into();
                    self.show_wizard = false;
                }
            }
            if close_clicked {
                self.show_wizard = false;
            }
        }
    }
}
fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("warn")
        .with_writer(std::io::stderr)
        .init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 700.0])
            .with_title("Midnight PDM"),
        ..Default::default()
    };
    eframe::run_native(
        "Midnight PDM",
        options,
        Box::new(|cc| Ok(Box::new(PdmApp::new(cc)))),
    )
}
