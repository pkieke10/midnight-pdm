//! Remote-change application + sync orchestration: poll change log,
//! apply manifests/deletes, sync_now, pending-action retry.

use super::*;

impl Daemon {
    // ---------- download / apply remote ----------

    /// Apply a server change event to the local vault.
    pub async fn apply_change(
        &self,
        rel_path: &str,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<()> {
        let rel = RelPath::new(rel_path)?;
        match event_type {
            "UPSERT_VERSION" => {
                let version = payload.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
                // Skip only if we already have this exact version and its
                // file hash on disk (not merely the version number, which
                // could hide a local replacement or a missed write).
                if let Some(f) = self.state.get_file(rel.as_str())? {
                    let hash_matches = payload
                        .get("file_hash")
                        .and_then(|v| v.as_str())
                        .map(|h| f.local_hash.as_deref() == Some(h))
                        .unwrap_or(true);
                    if f.synced_version == version
                        && version > 0
                        && hash_matches
                        && self.fs_path(&rel).exists()
                    {
                        return Ok(());
                    }
                }
                let manifest = self.client.manifest(rel.as_str(), version).await?;
                self.apply_manifest(&rel, &manifest, version).await
            }
            "DELETE" => self.apply_delete(&rel).await,
            "LOCK_ACQUIRED" | "LOCK_RELEASED" => self
                .refresh_lock_state(&rel)
                .await
                .context("refreshing lock state"),
            _ => Ok(()),
        }
    }

    pub(crate) async fn apply_manifest(
        &self,
        rel: &RelPath,
        manifest: &Manifest,
        version: i64,
    ) -> Result<()> {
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
                    self.state.set_sync_state(
                        rel.as_str(),
                        "CONFLICT",
                        Some("local edits preserved as conflict copy"),
                    )?;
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

        // atomic write via sibling temp file (ignored by watcher patterns);
        // assembled straight to disk — never held wholly in memory.
        if let Some(parent) = fs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = fs.with_file_name(format!(
            ".{}.pdm-tmp-{}",
            fs.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
            std::process::id()
        ));
        pdm_core::cas::assemble_to_file(&self.cas, manifest, &tmp)
            .context("assembling file from chunks")?;
        // If the file is read-only because another device locked it (or
        // because the OS still carries a stale read-only flag after a lock
        // release), clear that flag before replacing it. Windows refuses to
        // rename over a read-only target.
        if fs.exists() {
            set_writable(&fs, true)?;
        }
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
        // The writer may still hold an active lock after committing; keep
        // the file read-only on other devices until LOCK_RELEASED arrives.
        let locked_elsewhere = existing.as_ref().is_some_and(|f| {
            f.lock_expires_at.is_some_and(|exp| exp > now())
                && f.locked_by_user.is_some()
                && !f.is_locked_by_me
        });
        if locked_elsewhere {
            enforce_readonly(&fs, true)?;
        }
        tracing::info!(path = %rel, version, "applied remote version");
        Ok(())
    }

    pub(crate) async fn apply_delete(&self, rel: &RelPath) -> Result<()> {
        let fs = self.fs_path(rel);
        let existing = self.state.get_file(rel.as_str())?;
        if fs.exists() {
            if let Some(f) = &existing {
                let dirty = f.sync_state == "LOCAL_MODIFIED" || f.sync_state == "CONFLICT";
                if dirty {
                    let conflict_rel = rel.with_inserted_suffix(&format!(
                        ".conflict-{}-{}",
                        self.cfg.username,
                        now()
                    ));
                    std::fs::rename(&fs, conflict_rel.to_fs_path(&self.cfg.vault_path))?;
                    self.state.set_sync_state(
                        rel.as_str(),
                        "CONFLICT",
                        Some("remote delete; local copy preserved"),
                    )?;
                    return Ok(());
                }
            }
            set_writable(&fs, true)?;
            let _ = std::fs::remove_file(&fs);
        }
        self.state.delete_file_row(rel.as_str())?;
        Ok(())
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

    /// Regular files currently on disk under the vault (ignore rules applied).
    fn vault_files_on_disk(&self) -> Vec<RelPath> {
        let ignore =
            match pdm_core::ignore::IgnoreMatcher::new(self.cfg.effective_ignore_patterns()) {
                Ok(i) => i,
                Err(_) => return vec![],
            };
        let root = self.vault_path().to_path_buf();
        let mut out = Vec::new();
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
                if let Some(rel) = RelPath::from_fs_path(&root, &p) {
                    if !ignore.is_ignored(rel.as_str()) {
                        out.push(rel);
                    }
                }
            }
        }
        out
    }

    /// Reconcile disk vs tracked state: propagate deletes the watcher missed
    /// while the daemon was down, commit untracked/changed files, then pull
    /// remote changes. Fixes stale listings after offline edits.
    pub async fn reconcile_vault(&self) -> Result<SyncSummaryDto> {
        let mut summary = SyncSummaryDto::default();
        for f in self.state.list_files().unwrap_or_default() {
            let Ok(rel) = RelPath::new(&f.rel_path) else {
                continue;
            };
            if !self.fs_path(&rel).exists() {
                match self.handle_local_delete(&rel).await {
                    Ok(()) => summary.committed += 1,
                    Err(e) => summary.errors.push(format!("{}: {e}", f.rel_path)),
                }
            }
        }
        for rel in self.vault_files_on_disk() {
            // on_path_changed logs its own errors; nothing to collect here
            self.on_path_changed(&rel, false).await;
        }
        if let Err(e) = self.process_pending().await {
            summary.errors.push(format!("pending: {e}"));
        }
        match self.poll_changes().await {
            Ok(n) => summary.downloaded = n,
            Err(e) => summary.errors.push(format!("pull: {e}")),
        }
        Ok(summary)
    }

    /// Wipe every local vault file and tracking row, then replay the server
    /// change log so the vault mirrors the server exactly.
    pub async fn reset_vault(&self) -> Result<SyncSummaryDto> {
        let root = self.vault_path().to_path_buf();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    let _ = set_writable(&p, true);
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        self.state.wipe_local_files()?;
        self.state.meta_set("last_seq", "0")?;
        // replay the whole change log (paginated at 500 events per poll)
        for _ in 0..50 {
            if self.poll_changes().await? == 0 {
                break;
            }
        }
        Ok(SyncSummaryDto::default())
    }

    /// Poll server change log and apply events.
    pub async fn poll_changes(&self) -> Result<usize> {
        let since: i64 = self
            .state
            .meta_get("last_seq")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let changes = self.client.changes(since).await?;
        let mut last_applied = since;
        let mut applied = 0usize;
        for c in &changes {
            match self
                .apply_change(&c.rel_path, &c.event_type, &c.payload)
                .await
            {
                Ok(()) => {
                    last_applied = last_applied.max(c.seq);
                    applied += 1;
                }
                Err(e) => {
                    // Persist only the contiguous prefix that succeeded so
                    // this event is retried on the next poll/sync (including
                    // after permissions are repaired or chunks are available).
                    if last_applied > since {
                        self.state.meta_set("last_seq", &last_applied.to_string())?;
                    }
                    tracing::warn!(
                        path = %c.rel_path,
                        event = %c.event_type,
                        seq = c.seq,
                        "apply change failed: {e:#}"
                    );
                    return Err(e.context(format!(
                        "apply {} for {} (seq {})",
                        c.event_type, c.rel_path, c.seq
                    )));
                }
            }
        }
        if last_applied > since {
            self.state.meta_set("last_seq", &last_applied.to_string())?;
        }
        Ok(applied)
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
                self.state
                    .bump_action(a.id, a.retry_count + 1, now() + (1i64 << backoff) * 5)?;
            }
        }
        Ok(done)
    }
}
