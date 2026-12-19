//! Midnight PDM desktop UI (Slint). Talks to pdm-daemon over local IPC only.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

slint::include_modules!();

mod actions;
mod config;
mod ipc_client;
#[cfg(windows)]
mod tray;
mod update;

use config::{load_cfg, save_cfg, ClientCfg};
use ipc_client::{Ipc, UiMsg};
use pdm_ipc::proto::*;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy)]
struct FileViewFilter<'a> {
    nav: i32,
    status: i32,
    folder: &'a str,
    extension: &'a str,
}

// ---------- pure helpers ----------

/// Split a comma-separated extension list, trimming blanks and deduplicating
/// while preserving the user's order.
fn parse_extensions(raw: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| seen.insert((*s).to_string()))
        .map(str::to_string)
        .collect()
}

/// Glyph shown in the status column for a daemon sync state.
fn status_icon(state: SyncState) -> &'static str {
    match state {
        SyncState::Synced => "✓",
        SyncState::LocalModified => "●",
        SyncState::Syncing => "↻",
        SyncState::Conflict => "⚠",
        SyncState::LockedOther => "🔒",
        SyncState::Error => "✗",
        SyncState::Unknown => "?",
    }
}

/// Text shown in the lock column: our own lock, the other owner's name, or
/// empty when unlocked.
fn lock_label(is_locked_by_me: bool, locked_by_user: Option<&str>) -> String {
    if is_locked_by_me {
        "Locked by you".to_string()
    } else {
        locked_by_user
            .map(|user| format!("Locked by {user}"))
            .unwrap_or_else(|| "Available".to_string())
    }
}

fn lock_kind(is_locked_by_me: bool, locked_by_user: Option<&str>) -> &'static str {
    if is_locked_by_me {
        "me"
    } else if locked_by_user.is_some() {
        "team"
    } else {
        "available"
    }
}

fn sync_label(state: SyncState) -> (&'static str, &'static str) {
    match state {
        SyncState::Synced => ("Synced", "synced"),
        SyncState::LocalModified => ("Modified", "modified"),
        SyncState::Syncing => ("Syncing", "syncing"),
        SyncState::Conflict => ("Conflict", "conflict"),
        SyncState::LockedOther => ("Locked", "locked"),
        SyncState::Error => ("Error", "error"),
        SyncState::Unknown => ("Unknown", "unknown"),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn file_extension(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "FILE".into())
}

fn format_timestamp(timestamp: i64) -> String {
    use std::time::{Duration, UNIX_EPOCH};
    let Ok(timestamp) = u64::try_from(timestamp) else {
        return "unknown time".into();
    };
    let Ok(duration) = UNIX_EPOCH.elapsed() else {
        return "unknown time".into();
    };
    let now = duration.as_secs();
    if timestamp > now {
        return "just now".into();
    }
    let mins = Duration::from_secs(now - timestamp).as_secs() / 60;
    if mins < 60 {
        format!("{mins}m ago")
    } else if mins < 24 * 60 {
        format!("{}h ago", mins / 60)
    } else {
        format!("{}d ago", mins / (24 * 60))
    }
}

/// Case-insensitive substring filter over row paths.
fn matches_filter(path: &str, filter_lower: &str) -> bool {
    filter_lower.is_empty() || path.to_lowercase().contains(filter_lower)
}

fn file_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn top_level_folder(path: &str) -> &str {
    file_folder(path).split('/').next().unwrap_or("")
}

fn matches_folder_filter(path: &str, folder: &str) -> bool {
    folder.is_empty() || top_level_folder(path) == folder
}

fn shift_selection_range(visible: &[String], anchor: &str, target: &str) -> Option<Vec<String>> {
    let anchor_index = visible.iter().position(|path| path == anchor)?;
    let target_index = visible.iter().position(|path| path == target)?;
    let (start, end) = if anchor_index <= target_index {
        (anchor_index, target_index)
    } else {
        (target_index, anchor_index)
    };
    Some(visible[start..=end].to_vec())
}

fn grouped_file_rows(
    statuses: &[FileStatusDto],
    filter_lower: &str,
    expanded: &std::collections::HashSet<String>,
    selected_paths: &[String],
    filter: FileViewFilter<'_>,
) -> Vec<FileRow> {
    let mut groups: std::collections::BTreeMap<&str, Vec<&FileStatusDto>> =
        std::collections::BTreeMap::new();
    for status in statuses {
        let nav_match = match filter.nav {
            1 => status.is_locked_by_me || status.locked_by_user.is_some(),
            2 => matches!(
                status.sync_state,
                SyncState::LocalModified | SyncState::Syncing | SyncState::Error
            ),
            3 => status.sync_state == SyncState::Conflict,
            _ => true,
        };
        let status_match = match filter.status {
            1 => status.is_locked_by_me,
            2 => status.locked_by_user.is_some() && !status.is_locked_by_me,
            3 => matches!(
                status.sync_state,
                SyncState::LocalModified | SyncState::Syncing
            ),
            4 => status.sync_state == SyncState::Conflict,
            _ => true,
        };
        if nav_match
            && status_match
            && matches_folder_filter(&status.path, filter.folder)
            && (filter.extension.is_empty() || file_extension(&status.path) == filter.extension)
            && matches_filter(&status.path, filter_lower)
        {
            groups
                .entry(file_folder(&status.path))
                .or_default()
                .push(status);
        }
    }

    let mut rows = Vec::new();
    for (folder, files) in groups {
        let folder_key = folder.to_string();
        let is_expanded = !filter_lower.is_empty() || expanded.contains(&folder_key);
        rows.push(FileRow {
            icon: (if is_expanded { "▾" } else { "▸" }).into(),
            version: format!("{} files", files.len()).into(),
            lock: format!(
                "{} locked · {} modified",
                files
                    .iter()
                    .filter(|f| f.is_locked_by_me || f.locked_by_user.is_some())
                    .count(),
                files
                    .iter()
                    .filter(|f| f.sync_state == SyncState::LocalModified)
                    .count()
            )
            .into(),
            lock_kind: "available".into(),
            sync: "".into(),
            sync_kind: "".into(),
            path: if folder.is_empty() {
                "Vault root"
            } else {
                folder
            }
            .into(),
            name: "".into(),
            folder: folder_key.clone().into(),
            extension: "".into(),
            is_folder: true,
            is_selected: false,
        });
        if is_expanded {
            rows.extend(files.into_iter().map(|status| {
                let (sync, sync_kind) = sync_label(status.sync_state);
                FileRow {
                    icon: status_icon(status.sync_state).into(),
                    version: format!("v{}", status.version).into(),
                    lock: lock_label(status.is_locked_by_me, status.locked_by_user.as_deref())
                        .into(),
                    lock_kind: lock_kind(status.is_locked_by_me, status.locked_by_user.as_deref())
                        .into(),
                    sync: sync.into(),
                    sync_kind: sync_kind.into(),
                    path: status.path.clone().into(),
                    name: file_name(&status.path).into(),
                    folder: folder_key.clone().into(),
                    extension: file_extension(&status.path).into(),
                    is_folder: false,
                    is_selected: selected_paths.iter().any(|path| path == &status.path),
                }
            }));
        }
    }
    rows
}

// ---------- app ----------

struct PdmApp {
    ui: MainWindow,
    ipc: Ipc,
    inbox: std::sync::mpsc::Receiver<UiMsg>,
    inbox_tx: std::sync::mpsc::Sender<UiMsg>,
    show_wizard: bool,
    cfg: ClientCfg,
    statuses: Vec<FileStatusDto>,
    expanded_folders: std::collections::HashSet<String>,
    daemon: Option<DaemonStatusDto>,
    show_history_for: Option<String>,
    show_history_modal: bool,
    versions: Vec<VersionEntryDto>,
    status_msg: String,
    sync_summary: String,
    vault_name: String,
    filter: String,
    selected: Vec<String>,
    selection_anchor: Option<String>,
    nav_filter: i32,
    status_filter: i32,
    folder_filter: String,
    extension_filter: String,
    inspector_open: bool,
    inspector_tab: i32,
    show_reset_confirm: bool,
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
    last_daemon_spawn: std::time::Instant,
    daemon_seen: bool,
    #[cfg(windows)]
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
    update_info: Option<update::UpdateInfo>,
    update_dl: Option<(String, String)>, // (asset url, tag)
    update_msg: String,
    /// Bumped whenever UI-visible state changes; poll pushes model then.
    dirty: bool,
}

impl PdmApp {
    fn new(ui: MainWindow) -> Self {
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
            ui,
            ipc,
            inbox,
            inbox_tx,
            show_wizard: !configured,
            cfg,
            statuses: vec![],
            expanded_folders: std::collections::HashSet::from([String::new()]),
            daemon: None,
            show_history_for: None,
            show_history_modal: false,
            versions: vec![],
            status_msg: String::new(),
            sync_summary: String::new(),
            vault_name: "Vault".into(),
            filter: String::new(),
            selected: Vec::new(),
            selection_anchor: None,
            nav_filter: 0,
            status_filter: 0,
            folder_filter: String::new(),
            extension_filter: String::new(),
            inspector_open: true,
            inspector_tab: 0,
            show_reset_confirm: false,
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
            dirty: true,
        };
        app.refresh_all();
        app
    }

    fn refresh_all(&mut self) {
        self.ipc.call(Request::GetAllStatuses);
        self.ipc.call(Request::GetDaemonStatus);
        self.last_refresh = std::time::Instant::now();
        self.dirty = true;
    }

    fn drain(&mut self) {
        while let Ok(msg) = self.inbox.try_recv() {
            self.dirty = true;
            match msg {
                UiMsg::Statuses(v) => {
                    self.statuses = v;
                    self.selected
                        .retain(|path| self.statuses.iter().any(|status| &status.path == path));
                }
                UiMsg::DaemonStatus(s) => {
                    self.daemon_seen = s.running;
                    if let Some(path) = &s.vault_path {
                        if let Some(name) = std::path::Path::new(path)
                            .file_name()
                            .and_then(std::ffi::OsStr::to_str)
                        {
                            self.vault_name = name.to_string();
                        }
                    }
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
                    self.sync_summary = format!(
                        "{} committed · {} conflicts · {} errors",
                        s.committed,
                        s.conflicts,
                        s.errors.len()
                    );
                    if let Some(d) = &self.daemon {
                        self.daemon_seen = d.running;
                    }
                    self.refresh_all();
                }
                UiMsg::Versions(v) => self.versions = v,
                UiMsg::DeletionRequest { path, result } => {
                    if self.ui.get_deletion_path().as_str() == path {
                        self.ui.set_deletion_busy(false);
                        let (message, pending) = result.unwrap_or_else(|error| (error, false));
                        self.ui.set_deletion_message(message.into());
                        self.ui.set_deletion_pending(pending);
                    }
                }
                UiMsg::Authed { token } => {
                    self.wiz_token = token.clone();
                    // keep the UI field in sync so pull_inputs() doesn't
                    // clobber the session token with the empty password field
                    self.ui.set_wiz_token(token.into());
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
                    Some(_) => {
                        // no newer version — clear stale info and show up-to-date
                        self.update_info = None;
                        self.update_dl = None;
                        self.update_msg = "up to date".into();
                    }
                    None => {
                        self.update_info = None;
                        self.update_dl = None;
                        self.update_msg = "update check failed".into();
                    }
                },
                UiMsg::UpdateFile { path, tag } => {
                    self.apply_update(&path, &tag);
                }
                UiMsg::UpdateError(e) => {
                    self.update_msg = e;
                    self.update_dl = None;
                    self.dirty = true;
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
        self.selected.clone()
    }

    fn visible_statuses(&self) -> Vec<&FileStatusDto> {
        self.statuses
            .iter()
            .filter(|status| {
                matches_filter(&status.path, &self.filter.to_lowercase())
                    && matches_folder_filter(&status.path, &self.folder_filter)
                    && (self.extension_filter.is_empty()
                        || file_extension(&status.path) == self.extension_filter)
                    && match self.nav_filter {
                        1 => status.is_locked_by_me || status.locked_by_user.is_some(),
                        2 => matches!(
                            status.sync_state,
                            SyncState::LocalModified | SyncState::Syncing | SyncState::Error
                        ),
                        3 => status.sync_state == SyncState::Conflict,
                        _ => true,
                    }
                    && match self.status_filter {
                        1 => status.is_locked_by_me,
                        2 => status.locked_by_user.is_some() && !status.is_locked_by_me,
                        3 => matches!(
                            status.sync_state,
                            SyncState::LocalModified | SyncState::Syncing
                        ),
                        4 => status.sync_state == SyncState::Conflict,
                        _ => true,
                    }
            })
            .collect()
    }

    fn sync_inspector(&self) {
        let selected = self
            .selected
            .first()
            .and_then(|path| self.statuses.iter().find(|status| &status.path == path));
        let Some(status) = selected else {
            self.ui.set_inspector_has_file(false);
            self.ui.set_inspector_name("Select a file".into());
            self.ui.set_inspector_extension("FILE".into());
            self.ui.set_inspector_path("".into());
            self.ui.set_inspector_version("—".into());
            self.ui.set_inspector_lock("Available".into());
            self.ui.set_inspector_lock_kind("available".into());
            self.ui.set_inspector_sync("Unknown".into());
            self.ui.set_inspector_sync_kind("unknown".into());
            self.ui.set_inspector_device("".into());
            self.ui.set_inspector_expiry("".into());
            self.ui.set_inspector_error("".into());
            self.ui.set_inspector_can_lock(false);
            self.ui.set_inspector_can_unlock(false);
            return;
        };
        let (sync, sync_kind) = sync_label(status.sync_state);
        let locked_by = lock_label(status.is_locked_by_me, status.locked_by_user.as_deref());
        let selected_name = file_name(&status.path);
        self.ui.set_inspector_has_file(true);
        self.ui.set_inspector_name(selected_name.into());
        self.ui
            .set_inspector_extension(file_extension(&status.path).into());
        self.ui.set_inspector_path(status.path.clone().into());
        self.ui
            .set_inspector_version(format!("v{}", status.version).into());
        self.ui.set_inspector_lock(locked_by.into());
        self.ui.set_inspector_lock_kind(
            lock_kind(status.is_locked_by_me, status.locked_by_user.as_deref()).into(),
        );
        self.ui.set_inspector_sync(sync.into());
        self.ui.set_inspector_sync_kind(sync_kind.into());
        self.ui
            .set_inspector_device(status.locked_by_device.clone().unwrap_or_default().into());
        self.ui.set_inspector_expiry(
            status
                .lock_expires_at
                .map(format_timestamp)
                .unwrap_or_default()
                .into(),
        );
        self.ui
            .set_inspector_error(status.last_error.clone().unwrap_or_default().into());
        self.ui
            .set_inspector_can_lock(!status.is_locked_by_me && status.locked_by_user.is_none());
        self.ui.set_inspector_can_unlock(status.is_locked_by_me);
    }

    fn show_history(&mut self, path: String, modal: bool) {
        self.show_history_for = Some(path.clone());
        self.show_history_modal = modal;
        self.versions.clear();
        self.ipc.call(Request::GetVersionHistory { path });
        self.dirty = true;
    }

    fn view_changed(&mut self, filter: i32) {
        if filter >= 10 {
            self.nav_filter = 0;
            self.status_filter = filter - 10;
        } else {
            self.nav_filter = filter;
            self.status_filter = 0;
        }
        self.dirty = true;
    }

    fn folder_jump(&mut self, folder: SharedString) {
        self.folder_filter = folder.to_string();
        self.dirty = true;
    }

    fn extension_changed(&mut self, index: i32) {
        self.extension_filter = self
            .extension_names()
            .get(index.saturating_sub(1) as usize)
            .cloned()
            .unwrap_or_default();
        self.dirty = true;
    }

    fn extension_names(&self) -> Vec<String> {
        self.statuses
            .iter()
            .map(|status| file_extension(&status.path))
            .filter(|ext| ext != "FILE")
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn inspector_action(&mut self) {
        let Some(path) = self.selected.first().cloned() else {
            return;
        };
        if self
            .statuses
            .iter()
            .any(|s| s.path == path && s.is_locked_by_me)
        {
            self.row_unlock(path.into());
        } else {
            self.row_lock(path.into());
        }
    }

    /// Pull two-way wizard/filter inputs from the Slint model into Rust state.
    fn pull_inputs(&mut self) {
        let filter = self.ui.get_filter_text().to_string();
        if self.filter != filter {
            self.filter = filter;
            self.dirty = true;
        }
        self.wiz_server = self.ui.get_wiz_server().to_string();
        self.wiz_user = self.ui.get_wiz_user().to_string();
        self.wiz_pass = self.ui.get_wiz_pass().to_string();
        self.wiz_token = self.ui.get_wiz_token().to_string();
        self.wiz_vault = self.ui.get_wiz_vault_path().to_string();
        self.wiz_exts = self.ui.get_wiz_exts().to_string();
        self.wiz_new_vault = self.ui.get_wiz_new_vault().to_string();
        let idx = self.ui.get_vault_index();
        if idx >= 0 {
            self.wiz_vault_sel = idx as usize;
        }
        self.nav_filter = self.ui.get_nav_filter();
        self.status_filter = self.ui.get_status_filter();
        self.inspector_open = self.ui.get_inspector_open();
        self.inspector_tab = self.ui.get_inspector_tab();
        self.show_reset_confirm = self.ui.get_show_reset_confirm();
        self.show_wizard = self.ui.get_show_wizard();
    }

    /// Push all visible state into the Slint model.
    fn sync_ui(&mut self) {
        // header
        let (dtext, dok, vtext, pending) = match &self.daemon {
            Some(d) => (
                if d.running {
                    "daemon ready".to_string()
                } else {
                    "daemon offline".to_string()
                },
                d.running,
                String::new(),
                d.pending_actions,
            ),
            None => ("daemon unreachable".to_string(), false, String::new(), 0),
        };
        self.ui.set_daemon_text(dtext.into());
        self.ui.set_daemon_ok(dok);
        self.ui.set_vault_text(vtext.into());
        let dirty_files = self
            .statuses
            .iter()
            .filter(|status| {
                matches!(
                    status.sync_state,
                    SyncState::LocalModified | SyncState::Syncing | SyncState::Error
                )
            })
            .count();
        self.ui.set_pending_count((pending + dirty_files) as i32);
        self.ui.set_status_msg(self.status_msg.clone().into());
        self.ui.set_filter_text(self.filter.clone().into());
        self.ui
            .set_selected_path(self.selected.first().cloned().unwrap_or_default().into());
        self.ui.set_selected_count(self.selected.len() as i32);
        let selected_statuses: Vec<_> = self
            .selected
            .iter()
            .filter_map(|path| self.statuses.iter().find(|status| &status.path == path))
            .collect();
        let selectable = selected_statuses.len();
        self.ui.set_selection_can_lock(
            selectable > 0
                && selected_statuses
                    .iter()
                    .all(|status| !status.is_locked_by_me && status.locked_by_user.is_none()),
        );
        self.ui.set_selection_can_unlock(
            selectable > 0
                && selected_statuses
                    .iter()
                    .all(|status| status.is_locked_by_me),
        );
        self.ui
            .set_selection_can_history(self.selected.len() == 1 && selectable == 1);
        self.ui.set_nav_filter(self.nav_filter);
        self.ui.set_status_filter(self.status_filter);
        self.ui.set_folder_label(
            if self.folder_filter.is_empty() {
                "All Vault Files"
            } else {
                &self.folder_filter
            }
            .into(),
        );
        self.ui.set_inspector_open(self.inspector_open);
        self.ui.set_inspector_tab(self.inspector_tab);
        self.ui.set_show_reset_confirm(self.show_reset_confirm);
        self.ui.set_show_history_modal(self.show_history_modal);
        let folders: Vec<String> = self
            .statuses
            .iter()
            .map(|s| top_level_folder(&s.path).to_string())
            .filter(|f| !f.is_empty())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let folder_counts: Vec<i32> = folders
            .iter()
            .map(|folder| {
                self.statuses
                    .iter()
                    .filter(|s| top_level_folder(&s.path) == folder)
                    .count() as i32
            })
            .collect();
        self.ui.set_folders(ModelRc::new(VecModel::from(
            folders
                .iter()
                .cloned()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        self.ui
            .set_folder_counts(ModelRc::new(VecModel::from(folder_counts)));
        let extension_names = self.extension_names();
        let extensions = std::iter::once(SharedString::from("All types"))
            .chain(
                extension_names
                    .iter()
                    .map(|ext| SharedString::from(format!(".{ext}"))),
            )
            .collect::<Vec<_>>();
        self.ui
            .set_extensions(ModelRc::new(VecModel::from(extensions)));
        let display_extension_index = if self.extension_filter.is_empty() {
            0
        } else {
            extension_names
                .iter()
                .position(|ext| ext == &self.extension_filter)
                .map_or(0, |index| index as i32 + 1)
        };
        self.ui.set_display_extension_index(display_extension_index);
        self.ui.set_file_count(self.statuses.len() as i32);
        self.ui
            .set_visible_count(self.visible_statuses().len() as i32);
        self.ui
            .set_lock_count(self.statuses.iter().filter(|s| s.is_locked_by_me).count() as i32);
        self.ui.set_team_lock_count(
            self.statuses
                .iter()
                .filter(|s| s.locked_by_user.is_some() && !s.is_locked_by_me)
                .count() as i32,
        );
        self.ui.set_modified_count(
            self.statuses
                .iter()
                .filter(|s| s.sync_state == SyncState::LocalModified)
                .count() as i32,
        );
        self.ui.set_conflict_count(
            self.statuses
                .iter()
                .filter(|s| s.sync_state == SyncState::Conflict)
                .count() as i32,
        );
        let vault_path = self
            .daemon
            .as_ref()
            .and_then(|d| d.vault_path.clone())
            .unwrap_or_default();
        self.ui.set_local_folder_name(
            std::path::Path::new(&vault_path)
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or(&vault_path)
                .into(),
        );
        self.ui.set_vault_name(self.vault_name.clone().into());
        self.ui.set_auto_lock_summary(
            if self.cfg.auto_lock_extensions.is_empty() {
                "Disabled".to_string()
            } else {
                self.cfg.auto_lock_extensions.join(" · ")
            }
            .into(),
        );
        self.ui.set_sync_summary(
            if self.sync_summary.is_empty() {
                self.status_msg.clone()
            } else {
                self.sync_summary.clone()
            }
            .into(),
        );
        // two-way wizard fields: pull_inputs() ran first this poll, so
        // pushing back is a no-op unless state changed (e.g. authed token)
        self.ui.set_wiz_server(self.wiz_server.clone().into());
        self.ui.set_wiz_user(self.wiz_user.clone().into());
        self.ui.set_wiz_pass(self.wiz_pass.clone().into());
        self.ui.set_wiz_token(self.wiz_token.clone().into());
        self.ui.set_wiz_vault_path(self.wiz_vault.clone().into());
        self.ui.set_wiz_exts(self.wiz_exts.clone().into());
        self.ui.set_wiz_new_vault(self.wiz_new_vault.clone().into());

        // file rows (filter applied)
        let filter = self.filter.to_lowercase();
        let rows = grouped_file_rows(
            &self.statuses,
            &filter,
            &self.expanded_folders,
            &self.selected,
            FileViewFilter {
                nav: self.nav_filter,
                status: self.status_filter,
                folder: &self.folder_filter,
                extension: &self.extension_filter,
            },
        );
        self.ui.set_files(ModelRc::new(VecModel::from(rows)));
        self.sync_inspector();

        // wizard
        self.ui.set_show_wizard(self.show_wizard);
        self.ui.set_wiz_authed(self.wiz_authed);
        self.ui.set_wiz_busy(self.wiz_busy);
        let names: Vec<SharedString> = self
            .wiz_vaults
            .iter()
            .map(|(_, n)| SharedString::from(n.clone()))
            .collect();
        self.ui.set_vault_names(ModelRc::new(VecModel::from(names)));
        self.ui.set_vault_index(
            self.wiz_vault_sel
                .min(self.wiz_vaults.len().saturating_sub(1)) as i32,
        );

        // history dialog
        match &self.show_history_for {
            Some(p) => {
                self.ui.set_history_title(p.clone().into());
                let rows: Vec<VersionRow> = self
                    .versions
                    .iter()
                    .map(|v| VersionRow {
                        label: format!(
                            "{}  ·  {} B  ·  {}  ·  {}  ·  {}",
                            format_timestamp(v.created_at),
                            v.file_size,
                            v.author,
                            v.comment,
                            v.file_hash.get(..12).unwrap_or(&v.file_hash)
                        )
                        .into(),
                        version: v.version as i32,
                    })
                    .collect();
                self.ui.set_versions(ModelRc::new(VecModel::from(rows)));
            }
            None => self.ui.set_history_title("".into()),
        }

        // update dialog
        self.ui
            .set_show_update(self.update_info.is_some() || !self.update_msg.is_empty());
        if let Some(info) = &self.update_info {
            self.ui.set_update_tag(info.tag.clone().into());
            self.ui.set_update_url(info.url.clone().into());
        }
        self.ui.set_update_msg(self.update_msg.clone().into());
        self.ui.set_update_downloading(self.update_dl.is_some());

        self.dirty = false;
    }

    /// Called by the Slint timer every 50ms.
    fn poll(&mut self) {
        self.pull_inputs();
        self.drain();
        if self.last_refresh.elapsed() > std::time::Duration::from_secs(10) {
            self.refresh_all();
        }
        if self.dirty {
            self.sync_ui();
        }
    }

    // ---------- user actions (wired to Slint callbacks) ----------

    fn do_sync(&mut self) {
        self.ipc.call(Request::SyncNow { paths: None });
    }

    fn do_lock(&mut self) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.ipc.call(Request::LockFiles {
                paths,
                ttl_secs: None,
            });
        }
    }

    fn do_unlock(&mut self) {
        let paths = self.selected_paths();
        if !paths.is_empty() {
            self.ipc.call(Request::UnlockFiles {
                paths,
                commit_if_dirty: true,
            });
        }
    }

    fn do_refresh(&mut self) {
        self.ipc.call(Request::RefreshVault);
    }

    fn do_reset(&mut self) {
        self.show_reset_confirm = false;
        self.ipc.call(Request::ResetVault);
    }

    fn do_history(&mut self) {
        if let Some(p) = self.selected.first().cloned() {
            self.show_history_for = Some(p.clone());
            self.versions.clear();
            self.ipc.call(Request::GetVersionHistory { path: p });
            self.dirty = true;
        }
    }

    fn do_restore(&mut self, version: i32) {
        if let Some(p) = self.show_history_for.clone() {
            self.ipc.call(Request::RestoreVersion {
                path: p,
                version: version as u64,
            });
        }
    }

    fn do_close_history(&mut self) {
        self.show_history_for = None;
        self.show_history_modal = false;
        self.versions.clear();
        self.dirty = true;
    }

    fn row_clicked(&mut self, path: SharedString, shift: bool) {
        let path = path.to_string();
        let visible: Vec<_> = self
            .visible_statuses()
            .into_iter()
            .map(|status| status.path.clone())
            .collect();
        let range = if shift {
            self.selection_anchor
                .as_deref()
                .and_then(|anchor| shift_selection_range(&visible, anchor, &path))
        } else {
            None
        };
        if let Some(range) = range {
            self.selected = range;
        } else {
            self.selected = vec![path.clone()];
            self.selection_anchor = Some(path);
        }
        self.dirty = true;
    }

    fn row_selection_toggle(&mut self, path: SharedString) {
        let path = path.to_string();
        if let Some(index) = self.selected.iter().position(|selected| selected == &path) {
            self.selected.remove(index);
        } else {
            self.selected.push(path.clone());
            self.selection_anchor = Some(path);
        }
        self.dirty = true;
    }

    fn row_folder_toggle(&mut self, folder: SharedString) {
        let folder = folder.to_string();
        if !self.expanded_folders.insert(folder.clone()) {
            self.expanded_folders.remove(&folder);
        }
        self.dirty = true;
    }

    fn row_lock(&mut self, path: SharedString) {
        self.ipc.call(Request::LockFiles {
            paths: vec![path.to_string()],
            ttl_secs: None,
        });
    }

    fn row_unlock(&mut self, path: SharedString) {
        self.ipc.call(Request::UnlockFiles {
            paths: vec![path.to_string()],
            commit_if_dirty: true,
        });
    }

    fn row_history(&mut self, path: SharedString) {
        let p = path.to_string();
        self.selected = vec![p.clone()];
        self.selection_anchor = Some(p.clone());
        self.show_history(p, true);
        self.dirty = true;
    }

    fn do_setup(&mut self) {
        self.show_wizard = true;
        self.dirty = true;
    }

    fn wiz_close(&mut self) {
        self.show_wizard = false;
        self.dirty = true;
    }

    fn wiz_browse(&mut self) {
        if let Some(p) = rfd::FileDialog::new().pick_folder() {
            self.wiz_vault = p.display().to_string();
            self.ui.set_wiz_vault_path(self.wiz_vault.clone().into());
        }
    }

    fn wiz_server_base(&self) -> String {
        actions::server_base(&self.wiz_server)
    }

    /// Save & Start: persist client.toml, reload daemon, close wizard.
    fn wizard_save(&mut self) {
        let exts = parse_extensions(&self.wiz_exts);
        self.cfg.server_url = self.wiz_server_base();
        self.cfg.token = self.wiz_token.clone();
        self.cfg.username = self.wiz_user.clone();
        self.cfg.vault_path = std::path::PathBuf::from(&self.wiz_vault);
        self.cfg.vault_id = self.selected_vault_id().unwrap_or_else(|| "main".into());
        self.cfg.auto_lock_extensions = exts;
        if let Err(e) = save_cfg(&self.cfg) {
            self.status_msg = format!("save failed: {e}");
        } else {
            self.ipc.call(Request::ReloadConfig);
            self.status_msg = "configuration saved — daemon restarting".into();
            self.show_wizard = false;
        }
        self.dirty = true;
    }

    #[cfg(windows)]
    fn capture_hwnd(&mut self) {
        use raw_window_handle::HasWindowHandle as _;
        use slint::private_unstable_api::re_exports::WindowInner;
        if self.hwnd.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            return;
        }
        let inner = WindowInner::from_pub(&self.ui.window());
        let adapter = inner.window_adapter();
        if let Ok(h) = adapter.window_handle_06() {
            if let raw_window_handle::RawWindowHandle::Win32(w) = h.as_raw() {
                self.hwnd
                    .store(w.hwnd.get() as isize, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

/// Log to `<config dir>/pdm-ui.log` (GUI apps have no console on Windows,
/// so stderr tracing is invisible there). Rotates at ~1 MiB.
fn init_file_log() {
    let dir = config::config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("pdm-ui.log");
    if std::fs::metadata(&path)
        .map(|m| m.len() > 1_000_000)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&path, dir.join("pdm-ui.log.1"));
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };

    // panic hook -> same log file
    let panic_path = path.clone();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&panic_path)
        {
            let _ = writeln!(f, "PANIC: {info}");
        }
    }));

    #[derive(Clone)]
    struct FileMakeWriter(std::sync::Arc<std::sync::Mutex<std::fs::File>>);
    impl std::io::Write for FileMakeWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .flush()
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for FileMakeWriter {
        type Writer = Self;
        fn make_writer(&'a self) -> Self {
            self.clone()
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_writer(FileMakeWriter(std::sync::Arc::new(std::sync::Mutex::new(
            file,
        ))))
        .init();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_file_log();

    let ui = MainWindow::new()?;
    let window = ui.as_weak().upgrade().expect("main window is alive");
    let app = Rc::new(RefCell::new(PdmApp::new(window)));

    // ---------- wire callbacks ----------
    {
        let app = app.clone();
        ui.on_poll(move || app.borrow_mut().poll());
    }
    macro_rules! wire {
        ($cb:ident, $method:ident) => {{
            let app = app.clone();
            ui.$cb(move || app.borrow_mut().$method());
        }};
        ($cb:ident, $method:ident, $arg:ty) => {{
            let app = app.clone();
            ui.$cb(move |a: $arg| app.borrow_mut().$method(a));
        }};
    }
    wire!(on_do_sync, do_sync);
    wire!(on_do_lock, do_lock);
    wire!(on_do_unlock, do_unlock);
    wire!(on_do_history, do_history);
    wire!(on_do_refresh, do_refresh);
    wire!(on_do_reset, do_reset);
    wire!(on_do_restore, do_restore, i32);
    wire!(on_do_close_history, do_close_history);
    {
        let app = app.clone();
        ui.on_row_clicked(move |path: SharedString, shift: bool| {
            app.borrow_mut().row_clicked(path, shift);
        });
    }
    wire!(on_row_selection_toggle, row_selection_toggle, SharedString);
    wire!(on_row_lock, row_lock, SharedString);
    wire!(on_row_unlock, row_unlock, SharedString);
    wire!(on_row_history, row_history, SharedString);
    wire!(on_row_folder_toggle, row_folder_toggle, SharedString);
    wire!(on_view_changed, view_changed, i32);
    wire!(on_extension_changed, extension_changed, i32);
    wire!(on_folder_jump, folder_jump, SharedString);
    wire!(on_inspector_action, inspector_action);
    wire!(
        on_open_deletion_request,
        open_deletion_request,
        SharedString
    );
    wire!(on_submit_deletion_request, submit_deletion_request);
    wire!(on_reset_confirmed, do_reset);
    {
        let app = app.clone();
        ui.on_inspector_history(move |path: SharedString| {
            let mut app = app.borrow_mut();
            app.show_history(path.to_string(), false);
        });
    }
    wire!(on_do_setup, do_setup);
    wire!(on_wiz_close, wiz_close);
    wire!(on_wiz_browse, wiz_browse);
    {
        let app = app.clone();
        ui.on_upd_download(move || {
            let mut a = app.borrow_mut();
            // resolve the platform asset URL, then start the download
            if let Some(info) = &a.update_info {
                if let Some(asset) = update::pick_asset(info) {
                    let tag = info.tag.clone();
                    a.update_dl = Some((asset.url.clone(), tag));
                    a.dirty = true;
                }
            }
            a.start_update_download();
        });
    }
    {
        let app = app.clone();
        ui.on_upd_later(move || {
            let mut a = app.borrow_mut();
            a.update_info = None;
            a.update_dl = None;
            a.update_msg.clear();
            a.dirty = true;
        });
    }
    {
        let app = app.clone();
        ui.on_do_check_updates(move || app.borrow_mut().check_updates());
    }
    {
        let app = app.clone();
        ui.on_wiz_auth(move || app.borrow_mut().wizard_authenticate());
    }
    {
        let app = app.clone();
        ui.on_wiz_fetch_vaults(move || app.borrow_mut().fetch_vaults());
    }
    {
        let app = app.clone();
        ui.on_wiz_create_vault(move || app.borrow_mut().create_vault());
    }
    {
        let app = app.clone();
        ui.on_wiz_save(move || {
            let mut a = app.borrow_mut();
            a.pull_inputs();
            a.wizard_save();
        });
    }

    // Windows tray: capture HWND once the window is realized.
    #[cfg(windows)]
    {
        let app = app.clone();
        slint::Timer::default().start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(500),
            move || {
                let mut a = app.borrow_mut();
                a.capture_hwnd();
            },
        );
    }

    ui.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_trimmed_deduped_and_keep_order() {
        assert_eq!(
            parse_extensions(" .sldprt, .sldasm ,, .sldprt, .slddrw "),
            vec![".sldprt", ".sldasm", ".slddrw"]
        );
        assert!(parse_extensions(" , , ").is_empty());
        assert!(parse_extensions("").is_empty());
    }

    #[test]
    fn every_sync_state_has_a_distinct_icon() {
        let states = [
            SyncState::Synced,
            SyncState::LocalModified,
            SyncState::Syncing,
            SyncState::Conflict,
            SyncState::LockedOther,
            SyncState::Error,
            SyncState::Unknown,
        ];
        let icons: Vec<&str> = states.into_iter().map(status_icon).collect();
        assert_eq!(icons.len(), 7);
        for (i, icon) in icons.iter().enumerate() {
            assert!(!icon.is_empty());
            assert!(!icons[..i].contains(icon));
        }
    }

    #[test]
    fn lock_label_prefers_own_lock_then_owner() {
        assert_eq!(lock_label(true, Some("someone-else")), "Locked by you");
        assert_eq!(lock_label(false, Some("alice")), "Locked by alice");
        assert_eq!(lock_label(false, None), "Available");
    }

    #[test]
    fn filter_is_case_insensitive_and_matches_subpaths() {
        assert!(matches_filter("Parts/Bracket.sldprt", ""));
        assert!(matches_filter("Parts/Bracket.sldprt", "bracket"));
        assert!(matches_filter("Parts/Bracket.sldprt", "parts/"));
        assert!(!matches_filter("Parts/Bracket.sldprt", "assembly"));
    }

    #[test]
    fn grouped_rows_collapse_per_folder_and_filter_expands_matches() {
        let statuses = vec![
            FileStatusDto {
                path: "Parts/Bracket.sldprt".into(),
                sync_state: SyncState::Synced,
                version: 4,
                locked_by_user: None,
                locked_by_device: None,
                lock_expires_at: None,
                is_locked_by_me: false,
                last_error: None,
            },
            FileStatusDto {
                path: "Parts/Plate.sldprt".into(),
                sync_state: SyncState::Synced,
                version: 2,
                locked_by_user: None,
                locked_by_device: None,
                lock_expires_at: None,
                is_locked_by_me: false,
                last_error: None,
            },
            FileStatusDto {
                path: "readme.txt".into(),
                sync_state: SyncState::Synced,
                version: 1,
                locked_by_user: None,
                locked_by_device: None,
                lock_expires_at: None,
                is_locked_by_me: false,
                last_error: None,
            },
        ];
        let expanded = std::collections::HashSet::from([String::new()]);
        let selected = vec!["Parts/Plate.sldprt".to_string()];
        let all_files = FileViewFilter {
            nav: 0,
            status: 0,
            folder: "",
            extension: "",
        };
        let collapsed_rows = grouped_file_rows(&statuses, "", &expanded, &selected, all_files);
        assert_eq!(collapsed_rows.len(), 3);
        assert!(collapsed_rows.iter().filter(|row| row.is_folder).count() == 2);

        let filtered_rows =
            grouped_file_rows(&statuses, "bracket", &expanded, &selected, all_files);
        assert_eq!(filtered_rows.len(), 2);
        assert!(filtered_rows[0].is_folder);
        assert_eq!(filtered_rows[1].path, "Parts/Bracket.sldprt");
    }

    #[test]
    fn shift_selects_inclusive_range_in_either_direction() {
        let paths = vec![
            "a.txt".to_string(),
            "b.txt".to_string(),
            "c.txt".to_string(),
        ];
        assert_eq!(
            shift_selection_range(&paths, "a.txt", "c.txt"),
            Some(paths.clone())
        );
        assert_eq!(
            shift_selection_range(&paths, "c.txt", "a.txt"),
            Some(paths[0..=2].to_vec())
        );
        assert_eq!(shift_selection_range(&paths, "missing", "a.txt"), None);
    }

    #[test]
    fn folder_quick_jump_matches_immediate_parent_folder() {
        assert!(matches_folder_filter("Parts/Bracket.sldprt", "Parts"));
        assert!(!matches_folder_filter("Assemblies/Main.sldasm", "Parts"));
        assert!(matches_folder_filter("Parts/Sub/Bracket.sldprt", "Parts"));
        assert!(matches_folder_filter("Parts/Bracket.sldprt", ""));
    }

    #[test]
    fn lock_kinds_and_extension_labels_use_only_path_metadata() {
        assert_eq!(lock_kind(true, Some("other")), "me");
        assert_eq!(lock_kind(false, Some("alice")), "team");
        assert_eq!(lock_kind(false, None), "available");
        assert_eq!(file_extension("Parts/Bracket.SLDPRT"), "SLDPRT");
        assert_eq!(file_extension("README"), "FILE");
    }

    #[test]
    fn hierarchical_paths_belong_to_their_top_level_folder_jump() {
        assert_eq!(
            top_level_folder("Assemblies/Sub/Frame.sldprt"),
            "Assemblies"
        );
        assert!(matches_folder_filter(
            "Assemblies/Sub/Frame.sldprt",
            "Assemblies"
        ));
        assert!(!matches_folder_filter("Parts/Bracket.sldprt", "Assemblies"));
    }
}
