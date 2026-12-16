//! Midnight PDM desktop UI (egui). Talks to pdm-daemon over local IPC only.

use eframe::egui;
use pdm_ipc::proto::*;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

// ---------- config (mirrors pdm-daemon client.toml) ----------

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct ClientCfg {
    #[serde(default)]
    server_url: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    vault_path: PathBuf,
    #[serde(default = "default_vault")]
    vault_id: String,
    #[serde(default)]
    auto_lock_extensions: Vec<String>,
    #[serde(default)]
    ignore_patterns: Vec<String>,
}

fn default_vault() -> String {
    "main".into()
}

fn config_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(".")).join("pdm/client.toml")
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")).unwrap_or_else(|_| PathBuf::from(".")))
            .join("pdm/client.toml")
    }
}

fn load_cfg() -> ClientCfg {
    let p = config_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_cfg(c: &ClientCfg) -> anyhow::Result<()> {
    let p = config_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, toml::to_string_pretty(c)?)?;
    Ok(())
}

// ---------- IPC async bridge ----------

enum UiMsg {
    Statuses(Vec<FileStatusDto>),
    DaemonStatus(DaemonStatusDto),
    LockResult(LockBatchResult),
    UnlockResult(UnlockBatchResult),
    SyncSummary(SyncSummaryDto),
    Versions(Vec<VersionEntryDto>),
    OpResult(OperationResult),
    Error(String),
}

struct Ipc {
    tx: Sender<Request>,
}

impl Ipc {
    fn spawn() -> (Self, Receiver<UiMsg>) {
        let (req_tx, req_rx) = channel::<Request>();
        let (msg_tx, msg_rx) = channel::<UiMsg>();
        std::thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let msg_tx = msg_tx.clone();
                std::thread::spawn(move || {
                    let msg = match pdm_ipc::request(&req) {
                        Ok(resp) => match resp {
                            Response::FileStatuses(v) => UiMsg::Statuses(v),
                            Response::DaemonStatus(s) => UiMsg::DaemonStatus(s),
                            Response::LockBatch(b) => UiMsg::LockResult(b),
                            Response::UnlockBatch(b) => UiMsg::UnlockResult(b),
                            Response::SyncSummary(s) => UiMsg::SyncSummary(s),
                            Response::VersionHistory(v) => UiMsg::Versions(v),
                            Response::OperationResult(r) => UiMsg::OpResult(r),
                            Response::Ack => UiMsg::OpResult(OperationResult::ok("done")),
                        },
                        Err(e) => UiMsg::Error(e.to_string()),
                    };
                    let _ = msg_tx.send(msg);
                });
            }
        });
        (Self { tx: req_tx }, msg_rx)
    }

    fn call(&self, req: Request) {
        let _ = self.tx.send(req);
    }
}

// ---------- app ----------

struct PdmApp {
    ipc: Ipc,
    inbox: Receiver<UiMsg>,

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
    wiz_user: String,
    wiz_vault: String,
    wiz_exts: String,
    last_refresh: std::time::Instant,
}

impl PdmApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let (ipc, inbox) = Ipc::spawn();
        let cfg = load_cfg();
        let configured = !cfg.server_url.is_empty() && !cfg.token.is_empty() && !cfg.vault_path.as_os_str().is_empty();
        let mut app = Self {
            ipc,
            inbox,
            show_wizard: !configured,
            cfg,
            statuses: vec![],
            daemon: None,
            show_history_for: None,
            versions: vec![],
            status_msg: String::new(),
            filter: String::new(),
            selected: None,
            wiz_server: String::new(),
            wiz_token: String::new(),
            wiz_user: String::new(),
            wiz_vault: String::new(),
            wiz_exts: ".sldprt,.sldasm,.slddrw".into(),
            last_refresh: std::time::Instant::now() - std::time::Duration::from_secs(60),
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
                UiMsg::DaemonStatus(s) => self.daemon = Some(s),
                UiMsg::LockResult(b) => {
                    let granted = b.results.iter().filter(|r| matches!(r.status, LockStatus::Granted | LockStatus::Released)).count();
                    let conflicts = b.results.iter().filter(|r| matches!(r.status, LockStatus::Conflict)).count();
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
                UiMsg::OpResult(r) => {
                    self.status_msg = if r.ok { r.message.clone() } else { format!("error: {}", r.message) };
                    self.refresh_all();
                }
                UiMsg::Error(e) => self.status_msg = format!("ipc error: {e}"),
            }
        }
    }

    fn selected_paths(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }
}

impl eframe::App for PdmApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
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
                    let conn = if d.running { "● daemon" } else { "○ daemon" };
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
                });
            });
            ui.horizontal(|ui| {
                ui.label(&self.status_msg);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("filter paths…").desired_width(240.0));
                });
            });
        });

        // ---------- file table ----------
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut lock_clicked = false;
            let mut unlock_clicked = false;
            let mut hist_clicked = false;
            let mut restore_clicked: Option<u64> = None;

            egui::ScrollArea::both().auto_shrink([false; 2]).show(ui, |ui| {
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
                        let resp = ui.selectable_label(self.selected.as_deref() == Some(s.path.as_str()), &s.path);
                        if resp.clicked() {
                            self.selected = Some(s.path.clone());
                        }
                        if resp.secondary_clicked() {
                            self.show_history_for = Some(s.path.clone());
                            self.ipc.call(Request::GetVersionHistory { path: s.path.clone() });
                        }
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
                if !self.status_msg.is_empty() {
                    ui.separator();
                    ui.weak(&self.status_msg);
                }
            });

            if lock_clicked {
                let paths = self.selected_paths();
                self.ipc.call(Request::LockFiles { paths, ttl_secs: None });
            }
            if unlock_clicked {
                let paths = self.selected_paths();
                self.ipc.call(Request::UnlockFiles { paths, commit_if_dirty: true });
            }
            if hist_clicked {
                if let Some(p) = self.selected.clone() {
                    self.show_history_for = Some(p.clone());
                    self.ipc.call(Request::GetVersionHistory { path: p });
                }
            }

            // ---------- history popup ----------
            if let Some(path) = self.show_history_for.clone() {
                let mut open = true;
                egui::Window::new(format!("History: {path}"))
                    .open(&mut open)
                    .default_width(560.0)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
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
                    self.ipc.call(Request::RestoreVersion { path: p, version: v });
                }
            }
        });

        // ---------- setup wizard ----------
        if self.show_wizard {
            egui::Window::new("Midnight PDM — Setup")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Point this workstation at your pdm-server and vault folder.");
                    ui.add_space(8.0);
                    egui::Grid::new("wiz").num_columns(2).show(ui, |ui| {
                        ui.label("Server URL");
                        ui.text_edit_singleline(&mut self.wiz_server);
                        ui.end_row();
                        ui.label("Username");
                        ui.text_edit_singleline(&mut self.wiz_user);
                        ui.end_row();
                        ui.label("Auth token");
                        ui.add(egui::TextEdit::singleline(&mut self.wiz_token).password(true));
                        ui.end_row();
                        ui.label("Vault folder");
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut self.wiz_vault);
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
                        if ui.button("Save & Start").clicked() {
                            let exts: Vec<String> = self
                                .wiz_exts
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            self.cfg.server_url = self.wiz_server.trim_end_matches('/').to_string();
                            self.cfg.token = self.wiz_token.clone();
                            self.cfg.username = self.wiz_user.clone();
                            self.cfg.vault_path = PathBuf::from(&self.wiz_vault);
                            self.cfg.vault_id = "main".into();
                            self.cfg.auto_lock_extensions = exts;
                            if let Err(e) = save_cfg(&self.cfg) {
                                self.status_msg = format!("save failed: {e}");
                            } else {
                                // Ask the daemon to respawn with the new config.
                                self.ipc.call(Request::ReloadConfig);
                                self.status_msg = "configuration saved — daemon restarting".into();
                                self.show_wizard = false;
                            }
                        }
                        if ui.button("Close").clicked() {
                            self.show_wizard = false;
                        }
                    });
                });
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
