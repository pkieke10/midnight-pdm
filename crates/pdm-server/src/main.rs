use clap::{Parser, Subcommand};
use pdm_server::{api, backup::Repository, blobs, config, db, maintenance::Maintenance};

use anyhow::Result;
use std::collections::HashMap;
use std::{path::PathBuf, sync::Arc};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,pdm_server=debug".into()),
        )
        .init();

    let cli = Cli::parse();
    let config_path = cli.config.or_else(|| std::env::var("PDM_CONFIG").ok());
    let cfg = Arc::new(config::load(config_path.as_deref())?);
    if let Some(Command::Backup { action }) = cli.command {
        return tokio::task::spawn_blocking(move || run_backup_command(&cfg, action)).await?;
    }
    std::fs::create_dir_all(&cfg.data_dir)?;

    // SQLite (postgres driver is a documented future extension)
    if cfg.db_driver != "sqlite" {
        anyhow::bail!(
            "only sqlite driver is implemented in this build (got {})",
            cfg.db_driver
        );
    }
    let db = Arc::new(db::Db::open(&cfg.resolved_sqlite_path())?);

    // Bootstrap admin user on first run.
    if db.user_count()? == 0 {
        let admin_token = std::env::var("PDM_ADMIN_TOKEN").unwrap_or_else(|_| {
            let t = api::new_token();
            tracing::warn!("no users exist; generated admin token (save it!): {t}");
            t
        });
        let admin_id = uuid::Uuid::new_v4().to_string();
        db.create_user(
            &admin_id,
            "admin",
            &api::token_hash(&admin_token),
            "admin",
            None,
        )?;
        // Optional: give the bootstrap admin a web-UI password.
        if let Ok(pw) = std::env::var("PDM_ADMIN_PASSWORD") {
            if pw.len() >= 8 {
                let hash = api::hash_password(&pw).map_err(|e| anyhow::anyhow!("{e}"))?;
                db.set_password_hash("admin", &hash)?;
                tracing::info!("admin password set from PDM_ADMIN_PASSWORD");
            } else {
                tracing::warn!("PDM_ADMIN_PASSWORD ignored (min 8 chars)");
            }
        }
        tracing::info!("created default admin user 'admin'");
    }

    // Default vault if none exist.
    if db.list_vaults()?.is_empty() {
        db.create_vault(&uuid::Uuid::new_v4().to_string(), "main")?;
        tracing::info!("created default vault 'main'");
    }

    let blobs: Arc<dyn blobs::BlobStore> = match cfg.blob_backend.as_str() {
        "local" => Arc::new(blobs::LocalBlobStore::new(cfg.resolved_blobs_dir())),
        other => anyhow::bail!("unsupported blob backend '{other}' (only 'local' implemented)"),
    };
    let manifests = Arc::new(blobs::ManifestStore::new(cfg.manifests_dir()));
    db.migrate_vault_chunks(&manifests)?;
    let (events, _) = tokio::sync::broadcast::channel::<String>(1024);

    let state = api::AppState {
        db,
        blobs,
        manifests,
        config: cfg.clone(),
        maintenance: Maintenance::new(cfg.clone()),
        events,
        update_cache: Arc::new(std::sync::Mutex::new(None)),
        login_guard: Arc::new(std::sync::Mutex::new(HashMap::new())),
    };

    // Lock lease sweeper.
    {
        let db = state.db.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                ticker.tick().await;
                match db.sweep_expired() {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("swept {n} expired lock(s)"),
                    Err(e) => tracing::warn!("lock sweep failed: {e}"),
                }
            }
        });
    }

    state.maintenance.start();

    let app = api::router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind_addr).await?;
    tracing::info!(addr = %cfg.bind_addr, "pdm-server listening");

    if cfg.tls_cert_path.is_some() && cfg.tls_key_path.is_some() {
        // TLS termination is expected via reverse proxy in this build;
        // warn if cert paths were provided without an impl.
        tracing::warn!(
            "tls_cert_path set but in-process TLS is not yet implemented; use a reverse proxy"
        );
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(e) => {
                tracing::warn!("failed to install SIGTERM handler: {e}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(short, long, global = true)]
    config: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Manage offline-capable local backups
    Backup {
        #[command(subcommand)]
        action: BackupAction,
    },
}

#[derive(Subcommand)]
enum BackupAction {
    /// Create a snapshot and apply retention
    Create,
    /// List incremental and legacy snapshots
    List,
    /// Verify the database and every object in a snapshot
    Verify { id: String },
    /// Restore to a new directory
    Restore {
        id: String,
        #[arg(long)]
        destination: PathBuf,
    },
    /// Inspect unreferenced objects (use --apply to record grace and remove eligible objects)
    Gc {
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        apply: bool,
    },
}

fn run_backup_command(cfg: &config::ServerConfig, action: BackupAction) -> Result<()> {
    let repo = Repository::from_config(cfg)?;
    let output = match action {
        BackupAction::Create => serde_json::to_value(repo.create()?)?,
        BackupAction::List => serde_json::to_value(repo.list()?)?,
        BackupAction::Verify { id } => serde_json::to_value(repo.verify(&id)?)?,
        BackupAction::Restore { id, destination } => {
            repo.restore(&id, &destination)?;
            serde_json::json!({ "id": id, "destination": destination })
        }
        BackupAction::Gc { dry_run, apply } => serde_json::to_value(repo.gc(dry_run || !apply)?)?,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_flag_before_or_after_the_command() {
        let start = Cli::try_parse_from(["pdm-server", "-c", "a.toml"]).unwrap();
        assert_eq!(start.config.as_deref(), Some("a.toml"));
        assert!(start.command.is_none());
        let backup = Cli::try_parse_from([
            "pdm-server",
            "backup",
            "gc",
            "--dry-run",
            "--config",
            "b.toml",
        ])
        .unwrap();
        assert_eq!(backup.config.as_deref(), Some("b.toml"));
        assert!(matches!(
            backup.command,
            Some(Command::Backup {
                action: BackupAction::Gc {
                    dry_run: true,
                    apply: false
                }
            })
        ));
    }
}
