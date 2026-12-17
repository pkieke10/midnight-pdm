use pdm_server::{api, backup, blobs, config, db};

use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,pdm_server=debug".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    let config_path = args
        .iter()
        .position(|a| a == "--config" || a == "-c")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
        .or_else(|| {
            std::env::var("PDM_CONFIG")
                .ok()
                .map(|s| Box::leak(s.into_boxed_str()) as &str)
        });

    let cfg = config::load(config_path)?;
    std::fs::create_dir_all(&cfg.data_dir)?;

    // SQLite (postgres driver is a documented future extension)
    if cfg.db_driver != "sqlite" {
        anyhow::bail!(
            "only sqlite driver is implemented in this build (got {})",
            cfg.db_driver
        );
    }
    let db_path = cfg.resolved_sqlite_path();
    let db = Arc::new(db::Db::open(&db_path)?);

    // Bootstrap admin user on first run.
    if db.user_count()? == 0 {
        let admin_token = std::env::var("PDM_ADMIN_TOKEN").unwrap_or_else(|_| {
            let t = uuid::Uuid::new_v4().to_string() + &uuid::Uuid::new_v4().to_string();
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
    let (events, _) = tokio::sync::broadcast::channel::<String>(1024);

    let state = api::AppState {
        db,
        blobs,
        manifests,
        config: Arc::new(cfg.clone()),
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

    if cfg.backup_enabled {
        if let Some(dest) = cfg.backup_destination_dir.clone() {
            backup::spawn_backup_loop(
                cfg.data_dir.clone(),
                db_path,
                dest,
                cfg.backup_interval_minutes,
                cfg.retain_snapshots,
            );
        } else {
            tracing::warn!("backup enabled but no destination_dir configured");
        }
    }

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
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
