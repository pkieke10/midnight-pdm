//! Daemon core: ties config, state.db, server client, CAS cache, watcher
//! events, lock enforcement, and the IPC request handler together.

use anyhow::{Context, Result};
use futures::StreamExt;
use pdm_core::cas::LocalCas;
use pdm_core::compress::compress;
use pdm_core::hash::{blake3_hex, file_hash};
use pdm_core::manifest::{ChunkEntry, ChunkerInfo, Manifest};
use pdm_core::path::RelPath;
use pdm_ipc::proto::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::ClientConfig;
use crate::server_client::{ApiError, ServerClient};
use crate::state::{now, LocalFile, StateDb};

pub(crate) mod commit;
pub(crate) mod locks;
pub(crate) mod sync;

pub struct Daemon {
    pub cfg: ClientConfig,
    /// Path to client.toml — used when respawning after a config reload.
    pub config_path: PathBuf,
    pub state: StateDb,
    /// Daemon state dir (state.db, CAS cache, chunk temp files).
    pub state_dir: PathBuf,
    pub cas: LocalCas,
    pub client: ServerClient,
    /// Paths currently being committed (dedup watcher bursts).
    in_flight: Mutex<std::collections::HashSet<String>>,
    /// Serialize local lock acquisition and release with auto-lock commits.
    lock_actions: tokio::sync::Mutex<()>,
    /// Paths explicitly unlocked by the user; don't auto-lock them again in
    /// this daemon session, even if a delayed create event is still queued.
    auto_lock_suppressed: tokio::sync::Mutex<std::collections::HashSet<String>>,
}

impl Daemon {
    pub fn new(cfg: ClientConfig, state_dir: &Path, config_path: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&cfg.vault_path)
            .with_context(|| format!("vault path {}", cfg.vault_path.display()))?;
        let db_path = state_dir.join("state.db");
        let state = StateDb::open(&db_path)?;
        // Drop stale per-vault rows when the configured vault changes.
        let marker = format!("{}|{}", cfg.vault_path.display(), cfg.vault_id);
        state.reset_if_vault_changed(&marker)?;
        let cas = LocalCas::new(state_dir.join("cache").join("cas"));
        let client = ServerClient::new(&cfg.server_url, &cfg.token, &cfg.vault_id)?;
        Ok(Self {
            cfg,
            config_path,
            state,
            state_dir: state_dir.to_path_buf(),
            cas,
            client,
            in_flight: Mutex::new(std::collections::HashSet::new()),
            lock_actions: tokio::sync::Mutex::new(()),
            auto_lock_suppressed: tokio::sync::Mutex::new(std::collections::HashSet::new()),
        })
    }

    pub fn vault_path(&self) -> &Path {
        &self.cfg.vault_path
    }

    // ---------- watcher intake ----------

    /// Called by the watcher debounce task with a vault-relative path.
    /// `deleted` = file removed from disk.
    pub async fn on_path_changed(&self, rel: &RelPath, deleted: bool, created: bool) {
        let path_str = rel.as_str().to_string();
        if created {
            tracing::debug!(path = %path_str, "processing newly created filesystem path");
        }
        {
            let mut inflight = self.in_flight.lock().unwrap();
            if !inflight.insert(path_str.clone()) {
                return; // already processing
            }
        }
        let result = if deleted {
            self.handle_local_delete(rel).await
        } else {
            self.maybe_commit(rel, created).await
        };
        if let Err(e) = result {
            tracing::warn!(path = %path_str, "sync failed: {e:#}");
            let _ = self
                .state
                .set_sync_state(&path_str, "ERROR", Some(&e.to_string()));
        }
        self.in_flight.lock().unwrap().remove(&path_str);
    }

    pub(crate) fn fs_path(&self, rel: &RelPath) -> PathBuf {
        rel.to_fs_path(&self.cfg.vault_path)
    }

    /// Decide whether a changed file needs committing; handles lock checks.
    // ---------- status / history ----------

    pub fn file_statuses(&self, paths: &[String]) -> Vec<FileStatusDto> {
        let mut out = Vec::new();
        for p in paths {
            let st = match self.state.get_file(p) {
                Ok(Some(f)) => FileStatusDto {
                    path: p.clone(),
                    sync_state: parse_sync_state(&f.sync_state),
                    version: f.synced_version.max(0) as u64,
                    locked_by_user: f.locked_by_user.clone(),
                    locked_by_device: f.locked_by_device.clone(),
                    lock_expires_at: f.lock_expires_at,
                    is_locked_by_me: f.is_locked_by_me,
                    last_error: f.last_error.clone(),
                },
                _ => FileStatusDto {
                    path: p.clone(),
                    sync_state: SyncState::Unknown,
                    version: 0,
                    locked_by_user: None,
                    locked_by_device: None,
                    lock_expires_at: None,
                    is_locked_by_me: false,
                    last_error: None,
                },
            };
            out.push(st);
        }
        out
    }

    pub fn all_statuses(&self) -> Vec<FileStatusDto> {
        let files = self.state.list_files().unwrap_or_default();
        files
            .iter()
            .map(|f| FileStatusDto {
                path: f.rel_path.clone(),
                sync_state: parse_sync_state(&f.sync_state),
                version: f.synced_version.max(0) as u64,
                locked_by_user: f.locked_by_user.clone(),
                locked_by_device: f.locked_by_device.clone(),
                lock_expires_at: f.lock_expires_at,
                is_locked_by_me: f.is_locked_by_me,
                last_error: f.last_error.clone(),
            })
            .collect()
    }

    pub async fn version_history(&self, path: &str) -> Vec<VersionEntryDto> {
        match self.client.versions(path).await {
            Ok(vs) => vs
                .into_iter()
                .map(|v| VersionEntryDto {
                    version: v.version.max(0) as u64,
                    manifest_hash: v.manifest_hash,
                    file_size: v.file_size.max(0) as u64,
                    file_hash: v.file_hash,
                    author: v.author_user_id,
                    device_id: v.device_id,
                    comment: v.comment,
                    created_at: v.created_at,
                })
                .collect(),
            Err(e) => {
                tracing::warn!("version history failed for {path}: {e}");
                vec![]
            }
        }
    }

    /// Download a specific version and write it into the vault as the current file.
    pub async fn restore_version(&self, path: &str, version: u64) -> OperationResult {
        let rel = match RelPath::new(path) {
            Ok(r) => r,
            Err(e) => return OperationResult::err(e.to_string()),
        };
        match self.client.manifest(path, version as i64).await {
            Ok(manifest) => match self.apply_manifest(&rel, &manifest, version as i64).await {
                Ok(()) => OperationResult::ok(format!("restored v{version}")),
                Err(e) => OperationResult::err(e.to_string()),
            },
            Err(e) => OperationResult::err(e.to_string()),
        }
    }

    // ---------- IPC dispatch ----------

    pub async fn handle_request(&self, req: &Request) -> Response {
        match req {
            Request::GetFileStatuses { paths } => Response::FileStatuses(self.file_statuses(paths)),
            Request::GetAllStatuses => Response::FileStatuses(self.all_statuses()),
            Request::LockFiles { paths, ttl_secs } => {
                Response::LockBatch(self.lock_files(paths, *ttl_secs).await)
            }
            Request::UnlockFiles {
                paths,
                commit_if_dirty,
            } => Response::UnlockBatch(self.unlock_files(paths, *commit_if_dirty).await),
            Request::SyncNow { paths } => Response::SyncSummary(self.sync_now(paths.clone()).await),
            Request::RefreshVault => Response::SyncSummary(match self.reconcile_vault().await {
                Ok(s) => s,
                Err(e) => SyncSummaryDto {
                    errors: vec![e.to_string()],
                    ..Default::default()
                },
            }),
            Request::ResetVault => Response::SyncSummary(match self.reset_vault().await {
                Ok(s) => s,
                Err(e) => SyncSummaryDto {
                    errors: vec![e.to_string()],
                    ..Default::default()
                },
            }),
            Request::ForceUnlock { path, reason } => {
                Response::OperationResult(self.force_unlock(path, reason).await)
            }
            Request::GetVersionHistory { path } => {
                Response::VersionHistory(self.version_history(path).await)
            }
            Request::RestoreVersion { path, version } => {
                Response::OperationResult(self.restore_version(path, *version).await)
            }
            Request::GetDaemonStatus => Response::DaemonStatus(DaemonStatusDto {
                running: true,
                vault_path: Some(self.cfg.vault_path.display().to_string()),
                server_url: Some(self.cfg.server_url.clone()),
                username: Some(self.cfg.username.clone()),
                device_id: Some(self.cfg.device_id.clone()),
                pending_actions: self.state.pending_count().unwrap_or(0) as usize,
            }),
            Request::ReloadConfig => {
                // Respawn ourselves so the new client.toml is picked up.
                // On unix, wrap in a shell that waits for this process to
                // fully exit before exec'ing — otherwise the parent's socket
                // cleanup can unlink the child's freshly-bound IPC socket.
                let respawn = (|| -> std::io::Result<()> {
                    let exe = std::env::current_exe()?;
                    let cfg = self.config_path.clone();
                    #[cfg(unix)]
                    {
                        let ppid = std::process::id();
                        std::process::Command::new("sh")
                            .arg("-c")
                            .arg(format!(
                                "while kill -0 {ppid} 2>/dev/null; do sleep 0.1; done; exec '{}' --config '{}'",
                                exe.display(),
                                cfg.display()
                            ))
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn()?;
                    }
                    #[cfg(not(unix))]
                    {
                        std::process::Command::new(exe)
                            .arg("--config")
                            .arg(&cfg)
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn()?;
                    }
                    Ok(())
                })();
                match respawn {
                    Ok(_) => {
                        tracing::info!("config reload requested; respawning daemon");
                        tokio::spawn(async {
                            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                            std::process::exit(0);
                        });
                        Response::OperationResult(OperationResult::ok(
                            "daemon restarting with new config",
                        ))
                    }
                    Err(e) => Response::OperationResult(OperationResult::err(format!(
                        "respawn failed: {e}"
                    ))),
                }
            }
            Request::Shutdown => Response::Ack,
        }
    }
}

fn parse_sync_state(s: &str) -> SyncState {
    match s {
        "SYNCED" => SyncState::Synced,
        "LOCAL_MODIFIED" => SyncState::LocalModified,
        "SYNCING" => SyncState::Syncing,
        "CONFLICT" => SyncState::Conflict,
        "LOCKED_OTHER" => SyncState::LockedOther,
        "ERROR" => SyncState::Error,
        _ => SyncState::Unknown,
    }
}

/// Set file read-only (locked by other) or writable.
#[cfg(unix)]
pub fn set_writable(path: &Path, writable: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !path.exists() {
        return Ok(());
    }
    let meta = std::fs::metadata(path)?;
    let mut perms = meta.permissions();
    let mode = perms.mode();
    // preserve exec bits; toggle owner/group/other write
    let new_mode = if writable {
        mode | 0o200 // u+w at minimum
    } else {
        mode & !0o222
    };
    // when making writable restore typical file mode bits
    let new_mode = if writable && (mode & 0o222) == 0 {
        // was fully read-only; restore 644/755 style
        if mode & 0o111 != 0 {
            0o755
        } else {
            0o644
        }
    } else {
        new_mode
    };
    perms.set_mode(new_mode);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn enforce_readonly(path: &Path, readonly: bool) -> Result<()> {
    set_writable(path, !readonly)
}

#[cfg(windows)]
pub fn set_writable(path: &Path, writable: bool) -> Result<()> {
    // FILE_ATTRIBUTE_READONLY via windows-sys; implemented for Windows builds.
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;
    let current =
        unsafe { windows_sys::Win32::Storage::FileSystem::GetFileAttributesW(wide.as_ptr()) };
    if current == INVALID_FILE_ATTRIBUTES {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(2 | 3)) {
            return Ok(()); // missing file/directory is normal during lock events
        }
        return Err(error)
            .with_context(|| format!("reading file attributes for {}", path.display()));
    }
    let new = if writable {
        let attrs = current & !FILE_ATTRIBUTE_READONLY;
        if attrs == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attrs
        }
    } else {
        current | FILE_ATTRIBUTE_READONLY
    };
    let ok =
        unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), new) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("setting file attributes for {}", path.display()));
    }
    Ok(())
}

/// Atomically replace a destination with a fully assembled sibling temp file.
/// Windows `std::fs::rename` does not replace an existing destination, unlike
/// Unix rename, so use MoveFileExW(REPLACE_EXISTING) there.
pub(crate) fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let source_wide: Vec<u16> = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let destination_wide: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                source_wide.as_ptr(),
                destination_wide.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| {
                format!(
                    "replacing {} with {}",
                    destination.display(),
                    source.display()
                )
            });
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(source, destination).with_context(|| {
            format!(
                "replacing {} with {}",
                destination.display(),
                source.display()
            )
        })
    }
}

#[cfg(windows)]
pub(crate) fn enforce_readonly(path: &Path, readonly: bool) -> Result<()> {
    set_writable(path, !readonly)
}

#[cfg(test)]
mod file_operation_tests {
    use super::replace_file;

    #[test]
    fn replace_file_replaces_existing_destination() {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("model.step");
        let replacement = temp.path().join(".model.step.pdm-tmp");
        std::fs::write(&destination, b"old version").unwrap();
        std::fs::write(&replacement, b"new version").unwrap();

        replace_file(&replacement, &destination).unwrap();

        assert_eq!(std::fs::read(&destination).unwrap(), b"new version");
        assert!(!replacement.exists());
    }
}
