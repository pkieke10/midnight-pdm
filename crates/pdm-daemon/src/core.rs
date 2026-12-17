//! Daemon core: ties config, state.db, server client, CAS cache, watcher
//! events, lock enforcement, and the IPC request handler together.

use anyhow::{Context, Result};
use futures::StreamExt;
use pdm_core::cas::{assemble_and_verify, LocalCas};
use pdm_core::compress::compress;
use pdm_core::hash::{blake3_hex, file_hash};
use pdm_core::ignore::IgnoreMatcher;
use pdm_core::manifest::{ChunkEntry, ChunkerInfo, Manifest};
use pdm_core::path::RelPath;
use pdm_ipc::proto::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::ClientConfig;
use crate::server_client::{ApiError, ServerClient};
use crate::state::{now, LocalFile, StateDb};

pub struct Daemon {
    pub cfg: ClientConfig,
    /// Path to client.toml — used when respawning after a config reload.
    pub config_path: PathBuf,
    pub state: StateDb,
    pub cas: LocalCas,
    pub client: ServerClient,
    pub ignore: IgnoreMatcher,
    /// Canonical server vault id, resolved lazily.
    vault_id: Mutex<Option<String>>,
    /// Paths currently being committed (dedup watcher bursts).
    in_flight: Mutex<std::collections::HashSet<String>>,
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
        let client = ServerClient::new(&cfg.server_url, &cfg.token, &cfg.vault_id);
        let ignore = IgnoreMatcher::new(cfg.effective_ignore_patterns())?;
        Ok(Self {
            cfg,
            config_path,
            state,
            cas,
            client,
            ignore,
            vault_id: Mutex::new(None),
            in_flight: Mutex::new(std::collections::HashSet::new()),
        })
    }

    pub fn vault_path(&self) -> &Path {
        &self.cfg.vault_path
    }

    /// Resolve (and cache) the server-side vault id for this vault name.
    pub async fn resolve_vault_id(&self) -> Result<String> {
        if let Some(id) = self.vault_id.lock().unwrap().clone() {
            return Ok(id);
        }
        let vaults = self.client.list_vaults().await?;
        for v in vaults {
            if v.get("id").and_then(|x| x.as_str()) == Some(self.cfg.vault_id.as_str())
                || v.get("name").and_then(|x| x.as_str()) == Some(self.cfg.vault_id.as_str())
            {
                if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
                    *self.vault_id.lock().unwrap() = Some(id.to_string());
                    return Ok(id.to_string());
                }
            }
        }
        anyhow::bail!("vault '{}' not found on server", self.cfg.vault_id)
    }

    // ---------- watcher intake ----------

    /// Called by the watcher debounce task with a vault-relative path.
    /// `deleted` = file removed from disk.
    pub async fn on_path_changed(&self, rel: &RelPath, deleted: bool) {
        let path_str = rel.as_str().to_string();
        {
            let mut inflight = self.in_flight.lock().unwrap();
            if !inflight.insert(path_str.clone()) {
                return; // already processing
            }
        }
        let result = if deleted {
            self.handle_local_delete(rel).await
        } else {
            self.maybe_commit(rel).await
        };
        if let Err(e) = result {
            tracing::warn!(path = %path_str, "sync failed: {e:#}");
            let _ = self.state.set_sync_state(&path_str, "ERROR", Some(&e.to_string()));
        }
        self.in_flight.lock().unwrap().remove(&path_str);
    }

    fn fs_path(&self, rel: &RelPath) -> PathBuf {
        rel.to_fs_path(&self.cfg.vault_path)
    }

    /// Decide whether a changed file needs committing; handles lock checks.
    async fn maybe_commit(&self, rel: &RelPath) -> Result<()> {
        let fs = self.fs_path(rel);
        if !fs.is_file() {
            return Ok(());
        }
        let meta = std::fs::metadata(&fs)?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        let size = meta.len() as i64;

        let existing = self.state.get_file(rel.as_str())?;
        // If another user holds an active lock -> do not commit over them.
        if let Some(f) = &existing {
            if let (Some(exp), Some(_)) = (f.lock_expires_at, &f.locked_by_user) {
                if exp > now() && !f.is_locked_by_me {
                    self.state.set_sync_state(rel.as_str(), "LOCKED_OTHER", None)?;
                    return Ok(());
                }
            }
        }

        // auto-lock on edit for configured extensions
        if self.should_auto_lock(rel) {
            let _ = self.lock_files(&[rel.as_str().to_string()], None).await;
        }

        // If file unchanged since last commit (same size+mtime), skip.
        if let Some(f) = &existing {
            if f.local_mtime_ns == Some(mtime_ns) && f.local_size == Some(size)
                && f.sync_state == "SYNCED"
            {
                return Ok(());
            }
        }

        let hash = file_hash(&fs)?;
        if let Some(f) = &existing {
            if f.local_hash.as_deref() == Some(hash.as_str()) && f.sync_state == "SYNCED" {
                return Ok(());
            }
        }
        self.state.set_local_modified(rel.as_str(), &hash, size, mtime_ns)?;
        self.commit_file(rel).await
    }

    fn should_auto_lock(&self, rel: &RelPath) -> bool {
        if self.cfg.auto_lock_extensions.is_empty() {
            return false;
        }
        let ext = rel.extension().unwrap_or("").to_ascii_lowercase();
        self.cfg
            .auto_lock_extensions
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext))
    }

    async fn handle_local_delete(&self, rel: &RelPath) -> Result<()> {
        let existing = self.state.get_file(rel.as_str())?;
        if existing.is_none() {
            // never tracked -> ignore
            return Ok(());
        }
        // propagate delete unless locked by someone else
        if let Some(f) = &existing {
            if let (Some(exp), Some(_)) = (f.lock_expires_at, &f.locked_by_user) {
                if exp > now() && !f.is_locked_by_me {
                    return Ok(());
                }
            }
        }
        self.client.delete_file(rel.as_str()).await?;
        self.state.delete_file_row(rel.as_str())?;
        Ok(())
    }

    // ---------- commit pipeline ----------

    /// Full commit: chunk -> hash -> compress -> missing -> upload -> manifest.
    pub async fn commit_file(&self, rel: &RelPath) -> Result<()> {
        let fs = self.fs_path(rel);
        let file_bytes = std::fs::read(&fs).with_context(|| format!("read {}", fs.display()))?;
        let file_size = file_bytes.len() as u64;
        let whole_hash = blake3_hex(&file_bytes);

        let existing = self.state.get_file(rel.as_str())?;
        // Skip if already synced to this exact content.
        if let Some(f) = &existing {
            if f.sync_state == "SYNCED" && f.local_hash.as_deref() == Some(whole_hash.as_str()) {
                return Ok(());
            }
        }

        let ccfg = self.cfg.chunker_config();
        // Chunk + hash + compress in blocking thread.
        let chunks = tokio::task::spawn_blocking(move || -> Result<Vec<(u64, Vec<u8>, String, Vec<u8>, bool)>> {
            let cursor = std::io::Cursor::new(&file_bytes);
            let mut out = Vec::new();
            for c in pdm_core::chunker::chunk_reader(cursor, &ccfg) {
                let c = c?;
                let hash = blake3_hex(&c.data);
                let (stored, was_zstd) = compress(&c.data, 3)?;
                out.push((c.offset, c.data, hash, stored, was_zstd));
            }
            Ok(out)
        })
        .await??;

        // unique hashes for missing query
        let mut uniq: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (_, _, h, _, _) in &chunks {
            if seen.insert(h.clone()) {
                uniq.push(h.clone());
            }
        }
        let missing = self.client.missing_chunks(&uniq).await?;
        let missing_set: std::collections::HashSet<String> = missing.into_iter().collect();

        // upload missing chunks with bounded concurrency
        let uploads: Vec<_> = chunks
            .iter()
            .filter(|(_, _, h, _, _)| missing_set.contains(h))
            .map(|(_, _, h, stored, zstd)| (h.clone(), if *zstd { "zstd" } else { "none" }, stored.clone()))
            .collect();
        // dedup uploads by hash
        let mut up_seen = std::collections::HashSet::new();
        let uploads: Vec<_> = uploads
            .into_iter()
            .filter(|(h, _, _)| up_seen.insert(h.clone()))
            .collect();

        futures::stream::iter(uploads)
            .for_each_concurrent(6, |(h, codec, data)| async move {
                if let Err(e) = self.client.upload_chunk(&h, codec, &data).await {
                    tracing::warn!(chunk = %h, "chunk upload failed: {e}");
                }
            })
            .await;

        // verify no missing remain
        let still_missing = self.client.missing_chunks(&uniq).await?;
        if !still_missing.is_empty() {
            anyhow::bail!("{} chunks failed to upload", still_missing.len());
        }

        // cache chunks in local CAS for reuse
        for (_, _, h, stored, _) in &chunks {
            let _ = self.cas.put_blob(h, stored);
        }

        let prev_manifest = existing
            .as_ref()
            .and_then(|f| f.synced_manifest.clone())
            .unwrap_or_default();
        let prev_version = existing.as_ref().map(|f| f.synced_version).unwrap_or(0);

        let manifest = Manifest {
            schema_version: 1,
            vault_id: self.cfg.vault_id.clone(),
            rel_path: rel.as_str().to_string(),
            version: (prev_version + 1) as u64,
            parent_manifest_hash: prev_manifest,
            file_hash: whole_hash.clone(),
            file_size,
            chunker: ChunkerInfo {
                algorithm: "fastcdc-v2020".into(),
                min_bytes: ccfg.min_bytes,
                avg_bytes: ccfg.avg_bytes,
                max_bytes: ccfg.max_bytes,
            },
            chunks: chunks
                .iter()
                .map(|(off, data, h, _, _)| ChunkEntry {
                    hash: h.clone(),
                    offset: *off,
                    len: data.len() as u64,
                })
                .collect(),
            author: self.cfg.username.clone(),
            device_id: self.cfg.device_id.clone(),
            timestamp_unix: now(),
            comment: String::new(),
        };

        self.state.set_sync_state(rel.as_str(), "SYNCING", None)?;
        let (version, manifest_hash) = match self.client.commit_manifest(&manifest).await {
            Ok(r) => r,
            Err(ApiError::Http { status: 409, body }) => {
                // conflict: someone else committed; queue retry after pull
                self.state.set_sync_state(rel.as_str(), "CONFLICT", Some(&body))?;
                anyhow::bail!("commit conflict: {body}");
            }
            Err(e) => return Err(e.into()),
        };

        let mtime_ns = std::fs::metadata(&fs)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        self.state.mark_synced(
            rel.as_str(),
            version,
            &manifest_hash,
            &whole_hash,
            file_size as i64,
            mtime_ns,
        )?;
        tracing::info!(path = %rel, version, "committed new version");
        Ok(())
    }

    // ---------- download / apply remote ----------

    /// Apply a server change event to the local vault.
    pub async fn apply_change(&self, rel_path: &str, event_type: &str, payload: &serde_json::Value) -> Result<()> {
        let rel = RelPath::new(rel_path)?;
        match event_type {
            "UPSERT_VERSION" => {
                let version = payload.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
                // Skip if we already have this version synced.
                if let Some(f) = self.state.get_file(rel.as_str())? {
                    if f.synced_version == version && version > 0 {
                        return Ok(());
                    }
                }
                let manifest = self.client.manifest(rel.as_str(), version).await?;
                self.apply_manifest(&rel, &manifest, version).await
            }
            "DELETE" => self.apply_delete(&rel).await,
            "LOCK_ACQUIRED" | "LOCK_RELEASED" => {
                let _ = self.refresh_lock_state(&rel).await;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn apply_manifest(&self, rel: &RelPath, manifest: &Manifest, version: i64) -> Result<()> {
        let fs = self.fs_path(rel);
        let existing = self.state.get_file(rel.as_str())?;

        // If local file has uncommitted changes -> preserve as conflict copy.
        if fs.exists() {
            if let Some(f) = &existing {
                let dirty = f.sync_state == "LOCAL_MODIFIED" || f.sync_state == "CONFLICT";
                let local_differs = f.local_hash.as_deref() != Some(manifest.file_hash.as_str());
                if dirty && local_differs {
                    let conflict_rel = rel.with_inserted_suffix(&format!(
                        ".conflict-{}-{}",
                        self.cfg.username,
                        now()
                    ));
                    let conflict_fs = conflict_rel.to_fs_path(&self.cfg.vault_path);
                    if let Some(parent) = conflict_fs.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::copy(&fs, &conflict_fs)?;
                    self.state.set_sync_state(rel.as_str(), "CONFLICT", Some("local edits preserved as conflict copy"))?;
                    tracing::warn!(path = %rel, conflict = %conflict_rel, "remote update conflicts with local edits");
                    return Ok(());
                }
            }
        }

        // If local content already matches this manifest, just refresh
        // bookkeeping — don't rewrite the file (avoids watcher echo loops).
        if let Some(f) = &existing {
            if f.local_hash.as_deref() == Some(manifest.file_hash.as_str())
                && f.synced_version == version
            {
                let mh = manifest.manifest_hash()?;
                let mtime_ns = std::fs::metadata(&fs)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i64)
                    .unwrap_or(0);
                self.state.mark_synced(
                    rel.as_str(),
                    version,
                    &mh,
                    &manifest.file_hash,
                    manifest.file_size as i64,
                    mtime_ns,
                )?;
                return Ok(());
            }
        }

        // Ensure all chunks available locally (CAS), downloading missing.
        let hashes: Vec<String> = manifest.chunks.iter().map(|c| c.hash.clone()).collect();
        let mut missing_local: Vec<String> = hashes
            .iter()
            .filter(|h| !self.cas.has_blob(h))
            .cloned()
            .collect();
        missing_local.sort();
        missing_local.dedup();

        for h in &missing_local {
            let data = self.client.download_chunk(h).await?;
            self.cas.put_blob(h, &data)?;
        }

        let bytes = assemble_and_verify(&self.cas, manifest)
            .context("assembling file from chunks")?;

        // atomic write via sibling temp file (ignored by watcher patterns)
        if let Some(parent) = fs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = fs.with_file_name(format!(
            ".{}.pdm-tmp-{}",
            fs.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
            std::process::id()
        ));
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &fs)?;

        // update mtime/hash bookkeeping
        let mtime_ns = std::fs::metadata(&fs)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        let mh = manifest.manifest_hash()?;
        self.state.mark_synced(
            rel.as_str(),
            version,
            &mh,
            &manifest.file_hash,
            manifest.file_size as i64,
            mtime_ns,
        )?;
        tracing::info!(path = %rel, version, "applied remote version");
        Ok(())
    }

    async fn apply_delete(&self, rel: &RelPath) -> Result<()> {
        let fs = self.fs_path(rel);
        let existing = self.state.get_file(rel.as_str())?;
        if fs.exists() {
            if let Some(f) = &existing {
                let dirty = f.sync_state == "LOCAL_MODIFIED" || f.sync_state == "CONFLICT";
                if dirty {
                    let conflict_rel = rel.with_inserted_suffix(&format!(".conflict-{}-{}", self.cfg.username, now()));
                    std::fs::rename(&fs, conflict_rel.to_fs_path(&self.cfg.vault_path))?;
                    self.state.set_sync_state(rel.as_str(), "CONFLICT", Some("remote delete; local copy preserved"))?;
                    return Ok(());
                }
            }
            let _ = std::fs::remove_file(&fs);
        }
        self.state.delete_file_row(rel.as_str())?;
        Ok(())
    }

    async fn refresh_lock_state(&self, rel: &RelPath) -> Result<()> {
        let locks = self.client.locks_list(Some(&[rel.as_str().to_string()])).await?;
        if let Some(l) = locks.first() {
            let is_me = l.owner_device == self.cfg.device_id;
            self.state.set_lock_state(
                rel.as_str(),
                Some(&l.owner_user),
                Some(&l.owner_device),
                Some(l.expires_at),
                is_me,
            )?;
            enforce_readonly(&self.fs_path(rel), !is_me)?;
            if !is_me {
                self.state.set_sync_state(rel.as_str(), "LOCKED_OTHER", None)?;
            }
        } else {
            self.state.set_lock_state(rel.as_str(), None, None, None, false)?;
            // leave file permissions; next writer sets them
        }
        Ok(())
    }

    // ---------- locks (IPC-facing) ----------

    pub async fn lock_files(&self, paths: &[String], ttl_secs: Option<u64>) -> LockBatchResult {
        let ttl = ttl_secs.unwrap_or(self.cfg.lock_ttl_secs);
        match self.client.locks_acquire(paths, &self.cfg.device_id, ttl).await {
            Ok(resp) => {
                let mut results = Vec::new();
                for r in resp.results {
                    let granted = r.status == "granted";
                    let fs = self.cfg.vault_path.join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                    if granted {
                        let _ = set_writable(&fs, true);
                    } else {
                        let _ = set_writable(&fs, false);
                    }
                    // ensure local_files row exists for status reporting
                    if self.state.get_file(&r.path).ok().flatten().is_none() {
                        let _ = self.state.upsert_local_file(&LocalFile {
                            rel_path: r.path.clone(),
                            sync_state: if granted { "SYNCED".into() } else { "LOCKED_OTHER".into() },
                            ..Default::default()
                        });
                    }
                    self.state.set_lock_state(
                        &r.path,
                        r.locked_by.as_deref(),
                        None,
                        r.expires_at,
                        granted,
                    )
                    .ok();
                    results.push(LockResultDto {
                        path: r.path,
                        status: match r.status.as_str() {
                            "granted" => LockStatus::Granted,
                            "conflict" => LockStatus::Conflict,
                            _ => LockStatus::Error,
                        },
                        locked_by: r.locked_by,
                        expires_at: r.expires_at,
                        message: r.message,
                    });
                }
                LockBatchResult { results }
            }
            Err(e) => LockBatchResult {
                results: paths
                    .iter()
                    .map(|p| LockResultDto {
                        path: p.clone(),
                        status: LockStatus::Error,
                        locked_by: None,
                        expires_at: None,
                        message: Some(e.to_string()),
                    })
                    .collect(),
            },
        }
    }

    pub async fn unlock_files(&self, paths: &[String], commit_if_dirty: bool) -> UnlockBatchResult {
        // commit dirty files first
        if commit_if_dirty {
            for p in paths {
                if let Ok(rel) = RelPath::new(p) {
                    let _ = self.commit_file(&rel).await;
                }
            }
        }
        match self.client.locks_release(paths).await {
            Ok(resp) => {
                let mut out = Vec::new();
                for r in resp.results {
                    let released = r.status == "released";
                    if released {
                        // clear local lock bookkeeping so status/UI updates
                        let _ = self.state.set_lock_state(
                            &r.path, None, None, None, false,
                        );
                        // restore write access — we owned the lock
                        let fs = self
                            .cfg
                            .vault_path
                            .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                        let _ = set_writable(&fs, true);
                    }
                    out.push(LockResultDto {
                        path: r.path,
                        status: if released { LockStatus::Released } else { LockStatus::Error },
                        locked_by: None,
                        expires_at: None,
                        message: r.message,
                    });
                }
                UnlockBatchResult { results: out }
            }
            Err(e) => UnlockBatchResult {
                results: paths
                    .iter()
                    .map(|p| LockResultDto {
                        path: p.clone(),
                        status: LockStatus::Error,
                        locked_by: None,
                        expires_at: None,
                        message: Some(e.to_string()),
                    })
                    .collect(),
            },
        }
    }

    pub async fn force_unlock(&self, path: &str, _reason: &str) -> OperationResult {
        match self.client.force_unlock(path, _reason).await {
            Ok(true) => OperationResult::ok("force unlocked"),
            Ok(false) => OperationResult::err("no active lock"),
            Err(e) => OperationResult::err(e.to_string()),
        }
    }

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
            Request::GetFileStatuses { paths } => {
                Response::FileStatuses(self.file_statuses(paths))
            }
            Request::GetAllStatuses => Response::FileStatuses(self.all_statuses()),
            Request::LockFiles { paths, ttl_secs } => {
                Response::LockBatch(self.lock_files(paths, *ttl_secs).await)
            }
            Request::UnlockFiles { paths, commit_if_dirty } => {
                Response::UnlockBatch(self.unlock_files(paths, *commit_if_dirty).await)
            }
            Request::SyncNow { paths } => Response::SyncSummary(self.sync_now(paths.clone()).await),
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
                        Response::OperationResult(OperationResult::ok("daemon restarting with new config"))
                    }
                    Err(e) => Response::OperationResult(OperationResult::err(format!("respawn failed: {e}"))),
                }
            }
            Request::Shutdown => Response::Ack,
        }
    }

    /// Commit all dirty local files; returns summary.
    pub async fn sync_now(&self, paths: Option<Vec<String>>) -> SyncSummaryDto {
        let mut summary = SyncSummaryDto::default();
        let targets: Vec<String> = match paths {
            Some(ps) => ps,
            None => self
                .state
                .list_files()
                .unwrap_or_default()
                .into_iter()
                .filter(|f| f.sync_state == "LOCAL_MODIFIED" || f.sync_state == "ERROR")
                .map(|f| f.rel_path)
                .collect(),
        };
        for p in targets {
            match RelPath::new(&p) {
                Ok(rel) => match self.commit_file(&rel).await {
                    Ok(()) => summary.committed += 1,
                    Err(e) => summary.errors.push(format!("{p}: {e}")),
                },
                Err(e) => summary.errors.push(format!("{p}: {e}")),
            }
        }
        // Retry queued offline actions, then pull remote changes — "Sync Now"
        // must go both directions, not just push local commits.
        if let Err(e) = self.process_pending().await {
            summary.errors.push(format!("pending: {e}"));
        }
        match self.poll_changes().await {
            Ok(n) => summary.downloaded = n,
            Err(e) => summary.errors.push(format!("pull: {e}")),
        }
        summary
    }

    /// Poll server change log and apply events.
    pub async fn poll_changes(&self) -> Result<usize> {
        let since: i64 = self
            .state
            .meta_get("last_seq")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let changes = self.client.changes(since).await?;
        let mut max_seq = since;
        for c in &changes {
            max_seq = max_seq.max(c.seq);
            if let Err(e) = self.apply_change(&c.rel_path, &c.event_type, &c.payload).await {
                tracing::warn!(path = %c.rel_path, event = %c.event_type, "apply change failed: {e:#}");
            }
        }
        if max_seq > since {
            self.state.meta_set("last_seq", &max_seq.to_string())?;
        }
        Ok(changes.len())
    }

    /// Heartbeat all locks currently held by me.
    pub async fn heartbeat_locks(&self) -> Result<usize> {
        let mine: Vec<String> = self
            .state
            .list_files()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.is_locked_by_me)
            .map(|f| f.rel_path)
            .collect();
        if mine.is_empty() {
            return Ok(0);
        }
        self.client
            .locks_heartbeat(&mine, &self.cfg.device_id, self.cfg.lock_ttl_secs)
            .await
            .map_err(Into::into)
    }

    /// Retry queued offline actions (COMMIT_FILE etc).
    pub async fn process_pending(&self) -> Result<usize> {
        let due = self.state.due_actions(now())?;
        let mut done = 0;
        for a in due {
            let ok = match a.action_type.as_str() {
                "COMMIT_FILE" => match RelPath::new(&a.rel_path) {
                    Ok(rel) => self.commit_file(&rel).await.is_ok(),
                    Err(_) => false,
                },
                _ => false,
            };
            if ok {
                self.state.remove_action(a.id)?;
                done += 1;
            } else {
                let backoff = (a.retry_count + 1).min(6);
                self.state.bump_action(a.id, a.retry_count + 1, now() + (1i64 << backoff) * 5)?;
            }
        }
        Ok(done)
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
        if mode & 0o111 != 0 { 0o755 } else { 0o644 }
    } else {
        new_mode
    };
    perms.set_mode(new_mode);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(unix)]
fn enforce_readonly(path: &Path, readonly: bool) -> Result<()> {
    set_writable(path, !readonly)
}

#[cfg(windows)]
pub fn set_writable(path: &Path, writable: bool) -> Result<()> {
    // FILE_ATTRIBUTE_READONLY via windows-sys; implemented for Windows builds.
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;
        let current = windows_sys::Win32::Storage::FileSystem::GetFileAttributesW(wide.as_ptr());
        if current == INVALID_FILE_ATTRIBUTES {
            return Ok(()); // missing file etc.
        }
        let new = if writable {
            (current & !FILE_ATTRIBUTE_READONLY) | FILE_ATTRIBUTE_NORMAL
        } else {
            current | FILE_ATTRIBUTE_READONLY
        };
        windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), new);
    }
    Ok(())
}

#[cfg(windows)]
fn enforce_readonly(path: &Path, readonly: bool) -> Result<()> {
    set_writable(path, !readonly)
}
