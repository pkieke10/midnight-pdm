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

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,pdm_daemon=debug".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    let config_path = args
        .iter()
        .position(|a| a == "--config" || a == "-c")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(config::default_config_path);
    let state_dir = config::state_dir().join("daemon");

    let cfg = ClientConfig::load(&config_path)?;
    if !cfg.is_configured() {
        tracing::warn!(
            path = %config_path.display(),
            "client not configured; run `pdm-ui` or `pdm-cli setup` first. Idling."
        );
        // Still serve IPC so the UI can query status / run wizard.
    }

    let daemon = Arc::new(Daemon::new(cfg.clone(), &state_dir, config_path.clone())?);

    // IPC server (blocking thread -> tokio handle bridge)
    let handle = tokio::runtime::Handle::current();
    ipc::spawn_ipc_server(daemon.clone(), handle.clone());

    if cfg.is_configured() {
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
        // populates the server with current content.
        {
            let d = daemon.clone();
            let ignore = Arc::new(pdm_core::ignore::IgnoreMatcher::new(
                d.cfg.effective_ignore_patterns(),
            )?);
            let root = d.vault_path().to_path_buf();
            tokio::spawn(async move {
                let mut stack = vec![root.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else { continue };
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
                            tokio::spawn(async move { d.on_path_changed(&rel2, false).await });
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
            tokio::spawn(async move {
                while let Ok(ev) = events.recv() {
                    match ev {
                        watcher::VaultEvent::Changed(rel) => {
                            let d = d.clone();
                            let rel2 = rel.clone();
                            tokio::spawn(async move { d.on_path_changed(&rel2, false).await });
                        }
                        watcher::VaultEvent::Deleted(rel) => {
                            let d = d.clone();
                            let rel2 = rel.clone();
                            tokio::spawn(async move { d.on_path_changed(&rel2, true).await });
                        }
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
    }

    tracing::info!("pdm-daemon running");
    // run forever
    tokio::signal::ctrl_c().await.ok();
    Ok(())
}
