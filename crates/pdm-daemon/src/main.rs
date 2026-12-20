#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod core;
mod ipc;
mod server_client;
mod state;
mod watcher;

use anyhow::Result;
use config::ClientConfig;
use core::Daemon;
use std::path::PathBuf;
use std::sync::Arc;

/// Logging sink: stderr normally; a file on Windows release builds (no console).
#[cfg(all(windows, not(debug_assertions)))]
use std::io::Write as _;
#[cfg(all(windows, not(debug_assertions)))]
struct FileMakeWriter(std::sync::Arc<std::sync::Mutex<std::fs::File>>);
#[cfg(all(windows, not(debug_assertions)))]
impl std::io::Write for FileMakeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}
#[cfg(all(windows, not(debug_assertions)))]
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for FileMakeWriter {
    type Writer = FileMakeWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}
#[cfg(all(windows, not(debug_assertions)))]
impl Clone for FileMakeWriter {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let config_path = args
        .iter()
        .position(|a| a == "--config" || a == "-c")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(config::default_config_path);
    let state_dir = config::state_dir().join("daemon");

    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "info,pdm_daemon=debug".into())
    };
    #[cfg(all(windows, not(debug_assertions)))]
    {
        let _ = std::fs::create_dir_all(&state_dir);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(state_dir.join("pdm-daemon.log"))
            .unwrap_or_else(|_| std::fs::File::create("NUL").expect("null file"));
        tracing_subscriber::fmt()
            .with_env_filter(filter())
            .with_writer(FileMakeWriter(std::sync::Arc::new(std::sync::Mutex::new(
                file,
            ))))
            .init();
    }
    #[cfg(not(all(windows, not(debug_assertions))))]
    {
        tracing_subscriber::fmt().with_env_filter(filter()).init();
    }

    let cfg = ClientConfig::load(&config_path)?;
    if !cfg.is_configured() {
        tracing::warn!(
            path = %config_path.display(),
            "client not configured; run `pdm-ui` or `pdm-cli setup` first. Idling."
        );
        // Still serve IPC so the UI can query status / run wizard.
    }

    let daemon = Arc::new(Daemon::new(cfg.clone(), &state_dir, config_path.clone())?);

    if cfg.is_configured() {
        if let Err(e) = daemon.refresh_all_lock_states().await {
            tracing::warn!(
                "initial lock refresh failed; tracked files remain protected locally: {e:#}"
            );
        }
    }

    // IPC server (blocking thread -> tokio handle bridge)
    let handle = tokio::runtime::Handle::current();
    ipc::spawn_ipc_server(daemon.clone(), handle.clone());

    if cfg.is_configured() {
        // Capture what was already in the vault before startup network work.
        // Existing files are imported without auto-lock; a later-created path
        // may qualify for auto-lock even if initial scanning is still running.
        let initially_present: std::collections::HashSet<String> = daemon
            .vault_files_on_disk()
            .into_iter()
            .map(|rel| rel.as_str().to_string())
            .collect();

        // initial full sync of remote state
        {
            let d = daemon.clone();
            tokio::spawn(async move {
                if let Err(e) = d.poll_changes().await {
                    tracing::warn!("initial change poll failed: {e:#}");
                }
            });
        }

        // initial scan: enqueue every existing vault file so a fresh daemon
        // populates the server with current content. Take a snapshot before
        // starting the watcher; files absent from this snapshot are new even
        // if they are created while startup scanning is in progress.
        {
            let d = daemon.clone();
            let ignore = Arc::new(pdm_core::ignore::IgnoreMatcher::new(
                d.cfg.effective_ignore_patterns(),
            )?);
            let root = d.vault_path().to_path_buf();
            let scan_snapshot = initially_present.clone();
            let scan_sem = Arc::new(tokio::sync::Semaphore::new(32));
            tokio::spawn(async move {
                let mut stack = vec![root.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else {
                        continue;
                    };
                    for e in entries.flatten() {
                        let p = e.path();
                        if p.is_dir() {
                            stack.push(p);
                            continue;
                        }
                        if !p.is_file() {
                            continue;
                        }
                        if let Some(rel) = pdm_core::RelPath::from_fs_path(&root, &p) {
                            if ignore.is_ignored(rel.as_str()) {
                                continue;
                            }
                            let d = d.clone();
                            let rel2 = rel.clone();
                            let is_new_since_snapshot = !scan_snapshot.contains(rel.as_str());
                            let sem = scan_sem.clone();
                            tokio::spawn(async move {
                                let _permit = sem.acquire().await;
                                d.on_path_changed(&rel2, false, is_new_since_snapshot).await
                            });
                        }
                    }
                }
            });
        }

        // filesystem watcher -> debounced events -> commit pipeline
        {
            let d = daemon.clone();
            let ignore = Arc::new(pdm_core::ignore::IgnoreMatcher::new(
                d.cfg.effective_ignore_patterns(),
            )?);
            let debounce = std::time::Duration::from_millis(d.cfg.debounce_ms.max(100));
            let events = watcher::spawn(d.vault_path().to_path_buf(), ignore, debounce)?;
            // The watcher is now active. Catch files created after the startup
            // snapshot but before watcher activation and treat only those as
            // created; existing startup files remain imports, not auto-locks.
            let paths_after_watcher_start = d.vault_files_on_disk();
            let d_scan = d.clone();
            tokio::spawn(async move {
                while let Ok(ev) = events.recv() {
                    match ev {
                        watcher::VaultEvent::Changed(rel) => {
                            let d = d.clone();
                            let rel2 = rel.clone();
                            tokio::spawn(async move {
                                if d.fs_path(&rel2).is_dir() {
                                    d.on_directory_changed(&rel2, false).await;
                                } else {
                                    d.on_path_changed(&rel2, false, false).await;
                                }
                            });
                        }
                        watcher::VaultEvent::Created(rel) => {
                            let d = d.clone();
                            tokio::spawn(async move {
                                if d.fs_path(&rel).is_dir() {
                                    d.on_directory_changed(&rel, true).await;
                                } else {
                                    d.on_path_changed(&rel, false, true).await;
                                }
                            });
                        }
                        watcher::VaultEvent::Deleted(rel) => {
                            let d = d.clone();
                            let rel2 = rel.clone();
                            tokio::spawn(async move {
                                // The directory may already be gone, so its
                                // type can no longer be queried from disk.
                                // Reconcile both tracked children and a file
                                // at the event path; each operation is a no-op
                                // when the path has the other type.
                                d.on_directory_deleted(&rel2).await;
                                d.on_path_changed(&rel2, true, false).await;
                            });
                        }
                    }
                }
            });
            tokio::spawn(async move {
                for rel in paths_after_watcher_start {
                    if !initially_present.contains(rel.as_str()) {
                        d_scan.on_path_changed(&rel, false, true).await;
                    }
                }
            });
        }

        // periodic tasks: change poll, lock heartbeat, pending retries
        {
            let d = daemon.clone();
            let interval = d.cfg.sync_interval_secs.max(5);
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval));
                loop {
                    ticker.tick().await;
                    if let Err(e) = d.poll_changes().await {
                        tracing::debug!("change poll failed (offline?): {e:#}");
                    }
                    if let Err(e) = d.heartbeat_locks().await {
                        tracing::debug!("lock heartbeat failed: {e:#}");
                    }
                    if let Err(e) = d.process_pending().await {
                        tracing::debug!("pending retry failed: {e:#}");
                    }
                }
            });
        }

        // Watchers may miss events under load or for atomic directory moves
        // (common with Windows applications). Reconcile disk contents on a
        // slower cadence as a backstop for new, changed, and deleted files.
        {
            let d = daemon.clone();
            tokio::spawn(async move {
                let period = std::time::Duration::from_secs(60);
                let mut ticker =
                    tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                loop {
                    ticker.tick().await;
                    match d.reconcile_vault().await {
                        Ok(summary) if !summary.errors.is_empty() => {
                            tracing::warn!(
                                errors = summary.errors.len(),
                                first_error = %summary.errors[0],
                                "periodic vault reconciliation had errors"
                            );
                        }
                        Ok(summary) if summary.committed > 0 || summary.downloaded > 0 => {
                            tracing::info!(
                                committed = summary.committed,
                                downloaded = summary.downloaded,
                                "periodic vault reconciliation completed"
                            );
                        }
                        Ok(_) => {}
                        Err(e) => tracing::warn!("periodic vault reconciliation failed: {e:#}"),
                    }
                }
            });
        }
    }

    tracing::info!("pdm-daemon running");
    // run forever
    tokio::signal::ctrl_c().await.ok();
    Ok(())
}
