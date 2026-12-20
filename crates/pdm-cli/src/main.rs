//! Midnight PDM CLI — talks to pdm-daemon over local IPC, and can also
//! perform first-run setup (writes client.toml) and server admin tasks.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use pdm_ipc::proto::*;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "pdm",
    version,
    about = "Midnight PDM — file locking & sync client"
)]
struct Cli {
    /// Path to client.toml (default: platform config dir)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write/update client configuration (first-run setup)
    Setup {
        #[arg(long)]
        server: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        username: String,
        #[arg(long)]
        vault: PathBuf,
        #[arg(long, default_value = "main")]
        vault_id: String,
        #[arg(long, value_delimiter = ',')]
        auto_lock_exts: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        ignore: Vec<String>,
    },
    /// Show daemon status
    Status,
    /// List tracked files and their sync/lock state
    Files,
    /// Lock files (check out)
    Lock {
        #[arg(required = true)]
        paths: Vec<String>,
        #[arg(long)]
        ttl: Option<u64>,
    },
    /// Unlock files (check in); commits local changes first
    Unlock {
        #[arg(required = true)]
        paths: Vec<String>,
        #[arg(long, default_value_t = false)]
        no_commit: bool,
    },
    /// Force-unlock a file held by someone else (requires server admin)
    ForceUnlock {
        path: String,
        #[arg(long, default_value = "cli force unlock")]
        reason: String,
    },
    /// Reconcile local files and pull server changes; use unlock to check in edits
    Sync { paths: Vec<String> },
    /// Show version history for a file
    History { path: String },
    /// Restore a specific version into the vault
    Restore { path: String, version: u64 },
    /// Reload client.toml and restart the daemon
    Reload,
    /// Print the IPC socket path
    Socket,
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn req(r: Request) -> Result<Response> {
    pdm_ipc::request(&r).context("cannot reach pdm-daemon (is it running?)")
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("warn")
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    if let Cmd::Socket = cli.cmd {
        println!("{}", pdm_ipc::socket_display());
        return Ok(());
    }

    if let Cmd::Reload = cli.cmd {
        if let Response::OperationResult(r) = req(Request::ReloadConfig)? {
            println!(
                "{}",
                if r.ok {
                    r.message
                } else {
                    format!("failed: {}", r.message)
                }
            );
        }
        return Ok(());
    }

    if let Cmd::Setup {
        server,
        token,
        username,
        vault,
        vault_id,
        auto_lock_exts,
        ignore,
    } = cli.cmd
    {
        let mut cfg = pdm_daemon_config_empty()?;
        cfg.server_url = server;
        cfg.token = token;
        cfg.username = username;
        cfg.vault_path = vault;
        cfg.vault_id = vault_id;
        cfg.auto_lock_extensions = auto_lock_exts;
        cfg.ignore_patterns = ignore;
        let path = cli.config.clone().unwrap_or_else(pdm_cli_config_path);
        cfg.save(&path)?;
        println!("wrote {}", path.display());
        return Ok(());
    }

    match cli.cmd {
        Cmd::Status => {
            if let Response::DaemonStatus(s) = req(Request::GetDaemonStatus)? {
                print_json(&s)?;
            }
        }
        Cmd::Files => {
            if let Response::FileStatuses(v) = req(Request::GetAllStatuses)? {
                print_json(&v)?;
            }
        }
        Cmd::Lock { paths, ttl } => {
            if let Response::LockBatch(b) = req(Request::LockFiles {
                paths,
                ttl_secs: ttl,
            })? {
                print_json(&b)?;
            }
        }
        Cmd::Unlock { paths, no_commit } => {
            if let Response::UnlockBatch(b) = req(Request::UnlockFiles {
                paths,
                commit_if_dirty: !no_commit,
            })? {
                print_json(&b)?;
            }
        }
        Cmd::ForceUnlock { path, reason } => {
            if let Response::OperationResult(r) = req(Request::ForceUnlock { path, reason })? {
                println!("{}", if r.ok { "ok" } else { "failed" });
                println!("{}", r.message);
            }
        }
        Cmd::Sync { paths } => {
            let paths = if paths.is_empty() { None } else { Some(paths) };
            if let Response::SyncSummary(s) = req(Request::SyncNow { paths })? {
                print_json(&s)?;
            }
        }
        Cmd::History { path } => {
            if let Response::VersionHistory(v) = req(Request::GetVersionHistory { path })? {
                print_json(&v)?;
            }
        }
        Cmd::Restore { path, version } => match req(Request::RestoreVersion { path, version })? {
            Response::OperationResult(r) if r.ok => println!("ok: {}", r.message),
            Response::OperationResult(r) => anyhow::bail!("{}", r.message),
            _ => anyhow::bail!("unexpected response to restore request"),
        },
        Cmd::Setup { .. } | Cmd::Socket | Cmd::Reload => unreachable!(),
    }
    Ok(())
}

fn pdm_cli_config_path() -> PathBuf {
    // mirror daemon's config dir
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

// pdm-cli can't depend on pdm-daemon (daemon is a bin); construct a minimal
// TOMl document instead.
fn pdm_daemon_config_empty() -> Result<PdmConfigShim> {
    Ok(PdmConfigShim::default())
}

#[derive(Default, serde::Serialize)]
struct PdmConfigShim {
    server_url: String,
    token: String,
    username: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    device_id: String,
    vault_path: PathBuf,
    vault_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    auto_lock_extensions: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ignore_patterns: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chunker: Option<serde_json::Value>,
}

impl PdmConfigShim {
    fn save(&self, path: &std::path::Path) -> Result<()> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
    }
}
