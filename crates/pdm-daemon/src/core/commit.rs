//! Local-change commit pipeline: detect edits, chunk/hash/compress,
//! upload missing chunks, commit manifest.

use super::*;

fn should_auto_lock_new_file(created_event: bool, already_tracked: bool) -> bool {
    created_event && !already_tracked
}

fn is_remote_file_new(versions: &[crate::server_client::ServerVersion]) -> bool {
    versions.is_empty()
}

impl Daemon {
    pub(crate) async fn maybe_commit(&self, rel: &RelPath, created_event: bool) -> Result<()> {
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
        let hash = file_hash(&fs)?;

        let existing = self.state.get_file(rel.as_str())?;
        // If another user holds an active lock -> do not commit over them.
        if let Some(f) = &existing {
            if let (Some(exp), Some(_)) = (f.lock_expires_at, &f.locked_by_user) {
                if exp > now() && !f.is_locked_by_me {
                    if f.local_hash.as_deref() != Some(hash.as_str()) {
                        self.state
                            .set_local_modified(rel.as_str(), &hash, size, mtime_ns)?;
                        self.state.set_sync_state(
                            rel.as_str(),
                            "CONFLICT",
                            Some("local edit preserved; another device holds the lock"),
                        )?;
                    } else {
                        self.state
                            .set_sync_state(rel.as_str(), "LOCKED_OTHER", None)?;
                    }
                    return Ok(());
                }
            }
        }

        // If file unchanged since last commit (same size+mtime), skip.
        if let Some(f) = &existing {
            if f.local_mtime_ns == Some(mtime_ns)
                && f.local_size == Some(size)
                && f.sync_state == "SYNCED"
            {
                return Ok(());
            }
        }

        if let Some(f) = &existing {
            if f.local_hash.as_deref() == Some(hash.as_str()) && f.sync_state == "SYNCED" {
                return Ok(());
            }
        }

        // Auto-lock only newly created files for configured extensions.
        // Never auto-lock an already tracked CAD file when a content edit or
        // an unlock-induced Windows attribute notification is observed.
        let already_tracked = existing
            .as_ref()
            .is_some_and(|file| file.synced_version > 0);
        if should_auto_lock_new_file(created_event, already_tracked) && self.should_auto_lock(rel) {
            // Serialize the entire first-file lock+commit with explicit unlock.
            // Otherwise an unlock can complete while this task is awaiting the
            // history check, followed by this delayed task acquiring the lock.
            let _guard = self.lock_actions.lock().await;
            let is_suppressed = self
                .auto_lock_suppressed
                .lock()
                .await
                .contains(rel.as_str());
            if is_suppressed {
                tracing::debug!(path = %rel, "skipping auto-lock after explicit unlock");
            } else {
                match self.client.versions(rel.as_str()).await {
                    Ok(versions) if is_remote_file_new(&versions) => {
                        let is_suppressed = self
                            .auto_lock_suppressed
                            .lock()
                            .await
                            .contains(rel.as_str());
                        if is_suppressed {
                            tracing::debug!(path = %rel, "skipping auto-lock after explicit unlock");
                        } else {
                            tracing::info!(path = %rel, "auto-locking newly created file");
                            let result = self
                                .lock_files_inner(&[rel.as_str().to_string()], None, "auto")
                                .await;
                            for item in result.results {
                                if item.status != LockStatus::Granted {
                                    tracing::warn!(
                                        path = %item.path,
                                        status = ?item.status,
                                        message = ?item.message,
                                        "auto-lock attempt did not grant a lock"
                                    );
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!(path = %rel, "skipping auto-lock because remote file history could not be checked: {e}")
                    }
                }
            }

            self.state
                .set_local_modified(rel.as_str(), &hash, size, mtime_ns)?;
            return Ok(());
        }

        self.state
            .set_local_modified(rel.as_str(), &hash, size, mtime_ns)?;
        // Saving a local file records it as pending. Check-in happens only
        // from unlock, while the server lease is still held.
        Ok(())
    }

    pub(crate) fn should_auto_lock(&self, rel: &RelPath) -> bool {
        if self.cfg.auto_lock_extensions.is_empty() {
            return false;
        }
        let ext = rel.extension().unwrap_or("").to_ascii_lowercase();
        self.cfg
            .auto_lock_extensions
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext))
    }

    pub(crate) async fn handle_local_delete(&self, rel: &RelPath) -> Result<()> {
        let existing = self.state.get_file(rel.as_str())?;
        if existing.is_none() {
            // never tracked -> ignore
            return Ok(());
        }
        let file = existing.expect("checked above");
        if file.synced_version == 0 {
            self.state.delete_file_row(rel.as_str())?;
            return Ok(());
        }

        let owns_active_lock =
            file.is_locked_by_me && file.lock_expires_at.is_some_and(|expires| expires > now());
        if owns_active_lock {
            self.state
                .set_sync_state(rel.as_str(), "LOCAL_MODIFIED", None)?;
        } else {
            self.state.set_sync_state(
                rel.as_str(),
                "ERROR",
                Some("local deletion is not shared; lock the file before deleting it"),
            )?;
        }
        Ok(())
    }

    // ---------- commit pipeline ----------

    /// Full commit: chunk -> hash -> compress -> missing -> upload -> manifest.
    /// Streaming: the file is never held wholly in memory — pass 1 hashes it,
    /// pass 2 chunks/compresses each ~MiB chunk to a temp file, uploads, and
    /// only metadata is retained.
    pub async fn commit_file(&self, rel: &RelPath) -> Result<()> {
        if !self.state.get_file(rel.as_str())?.is_some_and(|file| {
            file.is_locked_by_me && file.lock_expires_at.is_some_and(|expires| expires > now())
        }) {
            anyhow::bail!("lock this file before checking it in");
        }
        let fs = self.fs_path(rel);
        let file_size = std::fs::metadata(&fs)?.len();

        // Pass 1: stream the file through BLAKE3 for the whole-file hash.
        let whole_hash = {
            use std::io::Write;
            struct HashWriter<'a>(&'a mut blake3::Hasher);
            impl Write for HashWriter<'_> {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    self.0.update(buf);
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let f = std::fs::File::open(&fs)?;
            let mut h = blake3::Hasher::new();
            std::io::copy(&mut std::io::BufReader::new(f), &mut HashWriter(&mut h))?;
            h.finalize().to_hex().to_string()
        };

        let existing = self.state.get_file(rel.as_str())?;
        // Skip if already synced to this exact content.
        if let Some(f) = &existing {
            if f.sync_state == "SYNCED" && f.local_hash.as_deref() == Some(whole_hash.as_str()) {
                return Ok(());
            }
        }

        let ccfg = self.cfg.chunker_config();

        // Pass 2 (blocking): chunk + compress each chunk to a temp file.
        // Retains only (offset, hash, len, codec, tmp_path) per chunk.
        struct PendingChunk {
            offset: u64,
            hash: String,
            len: u64,
            codec: &'static str,
            tmp: PathBuf,
        }
        struct TmpDir(PathBuf);
        impl Drop for TmpDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let tmpdir = TmpDir(self.state_dir.join("tmp-chunks").join(format!(
            "{}-{}",
            std::process::id(),
            now()
        )));
        std::fs::create_dir_all(&tmpdir.0)?;

        let fs2 = fs.clone();
        let tmpdir2 = tmpdir.0.clone();
        let (chunks, chunked_hash, chunked_size): (Vec<PendingChunk>, String, u64) =
            tokio::task::spawn_blocking(move || -> Result<_> {
                let f = std::fs::File::open(&fs2)?;
                let mut out = Vec::new();
                let mut whole_hasher = blake3::Hasher::new();
                let mut total_size = 0u64;
                for c in pdm_core::chunker::chunk_reader(std::io::BufReader::new(f), &ccfg) {
                    let c = c?;
                    whole_hasher.update(&c.data);
                    total_size = total_size
                        .checked_add(c.data.len() as u64)
                        .ok_or_else(|| anyhow::anyhow!("file size overflow while chunking"))?;
                    let hash = blake3_hex(&c.data);
                    let (stored, was_zstd) = compress(&c.data, 3)?;
                    let codec = if was_zstd { "zstd" } else { "none" };
                    // dedup: identical chunk content -> identical tmp file
                    let tmp = tmpdir2.join(&hash);
                    if !tmp.exists() {
                        std::fs::write(&tmp, &stored)?;
                    }
                    out.push(PendingChunk {
                        offset: c.offset,
                        hash,
                        len: c.data.len() as u64,
                        codec,
                        tmp,
                    });
                }
                Ok((
                    out,
                    whole_hasher.finalize().to_hex().to_string(),
                    total_size,
                ))
            })
            .await??;

        // Pass 1 hashes the input for the manifest; pass 2 chunks and stages
        // it for upload. Editors on Windows can briefly keep writing or
        // replacing files around unlock, so refuse to publish a manifest if
        // those two reads observed different snapshots.
        if chunked_hash != whole_hash || chunked_size != file_size {
            let message = "file changed while preparing commit; retry after the write finishes";
            self.state
                .set_sync_state(rel.as_str(), "ERROR", Some(message))?;
            anyhow::bail!("{message}");
        }

        // unique hashes for missing query
        let mut uniq: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for c in &chunks {
            if seen.insert(c.hash.clone()) {
                uniq.push(c.hash.clone());
            }
        }
        let missing = self.client.missing_chunks(&uniq).await?;
        let missing_set: std::collections::HashSet<String> = missing.into_iter().collect();

        // Load each unique chunk once: cache to local CAS and upload if missing.
        let mut by_hash: std::collections::HashMap<String, (&'static str, Vec<u8>)> =
            std::collections::HashMap::new();
        for c in &chunks {
            if by_hash.contains_key(&c.hash) {
                continue;
            }
            let data = std::fs::read(&c.tmp)?;
            by_hash.insert(c.hash.clone(), (c.codec, data));
        }
        for (h, (_, data)) in &by_hash {
            let _ = self.cas.put_blob(h, data);
        }
        let uploads: Vec<(String, &'static str, Vec<u8>)> = by_hash
            .iter()
            .filter(|(h, _)| missing_set.contains(*h))
            .map(|(h, (codec, data))| (h.clone(), *codec, data.clone()))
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
                .map(|c| ChunkEntry {
                    hash: c.hash.clone(),
                    offset: c.offset,
                    len: c.len,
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
                self.state
                    .set_sync_state(rel.as_str(), "CONFLICT", Some(&body))?;
                anyhow::bail!("commit conflict: {body}");
            }
            Err(e) => {
                self.state
                    .set_sync_state(rel.as_str(), "ERROR", Some(&e.to_string()))?;
                return Err(e.into());
            }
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
}

#[cfg(test)]
mod auto_lock_tests {
    use super::{is_remote_file_new, should_auto_lock_new_file};

    #[test]
    fn auto_lock_is_only_requested_for_new_file_create_events() {
        assert!(should_auto_lock_new_file(true, false));
        assert!(!should_auto_lock_new_file(false, false));
        assert!(!should_auto_lock_new_file(true, true));
        assert!(!should_auto_lock_new_file(false, true));
    }

    #[test]
    fn existing_remote_history_prevents_auto_lock_after_replacement_events() {
        assert!(is_remote_file_new(&[]));
        let history = vec![crate::server_client::ServerVersion {
            version: 1,
            manifest_hash: "manifest".into(),
            file_size: 4,
            file_hash: "hash".into(),
            author_user_id: "user".into(),
            device_id: "device".into(),
            comment: String::new(),
            created_at: 0,
        }];
        assert!(!is_remote_file_new(&history));
    }
}
