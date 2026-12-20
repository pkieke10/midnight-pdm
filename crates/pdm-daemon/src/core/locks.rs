//! Lock/lease management: acquire, release, heartbeat, force-unlock,
//! local lock-state refresh.

use super::*;

fn can_release_after_commit(commit_if_dirty: bool, commit_result: Result<()>) -> Result<()> {
    if commit_if_dirty {
        commit_result.map_err(|e| anyhow::anyhow!("commit failed; lock retained: {e:#}"))
    } else {
        Ok(())
    }
}

impl Daemon {
    /// Refresh every tracked file's lease and enforce checkout permissions in
    /// one server request. If the server is unavailable, retain a still-valid
    /// local lease but keep all other tracked files read-only.
    pub(crate) async fn refresh_all_lock_states(&self) -> Result<()> {
        let files = self.state.list_files()?;
        let locks = self.client.locks_list(None).await;
        let locks = match locks {
            Ok(locks) => locks
                .into_iter()
                .map(|lock| (lock.path.clone(), lock))
                .collect::<std::collections::HashMap<_, _>>(),
            Err(error) => {
                for file in files {
                    let held_here = file.is_locked_by_me
                        && file.lock_expires_at.is_some_and(|expires| expires > now());
                    let _ = enforce_readonly(
                        &self
                            .cfg
                            .vault_path
                            .join(file.rel_path.replace('/', std::path::MAIN_SEPARATOR_STR)),
                        file.synced_version > 0 && !held_here,
                    );
                }
                return Err(error.into());
            }
        };
        for file in files {
            let fs = self
                .cfg
                .vault_path
                .join(file.rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(lock) = locks.get(&file.rel_path) {
                let is_me = lock.owner_device == self.cfg.device_id;
                self.state.set_lock_state(
                    &file.rel_path,
                    Some(&lock.owner_user),
                    Some(&lock.owner_device),
                    Some(lock.expires_at),
                    is_me,
                )?;
                if !is_me {
                    if !matches!(
                        file.sync_state.as_str(),
                        "LOCAL_MODIFIED" | "CONFLICT" | "ERROR"
                    ) {
                        self.state
                            .set_sync_state(&file.rel_path, "LOCKED_OTHER", None)?;
                    }
                } else if file.sync_state == "LOCKED_OTHER" {
                    self.state.set_sync_state(&file.rel_path, "SYNCED", None)?;
                }
                enforce_readonly(&fs, !is_me)?;
            } else {
                self.state
                    .set_lock_state(&file.rel_path, None, None, None, false)?;
                if file.sync_state == "LOCKED_OTHER" {
                    self.state.set_sync_state(&file.rel_path, "SYNCED", None)?;
                }
                enforce_readonly(&fs, file.synced_version > 0)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn refresh_lock_state(&self, rel: &RelPath) -> Result<()> {
        let locks = self
            .client
            .locks_list(Some(&[rel.as_str().to_string()]))
            .await?;
        let fs = self.fs_path(rel);
        let previous = self.state.get_file(rel.as_str())?;
        let previous_state = previous
            .as_ref()
            .map(|f| f.sync_state.as_str())
            .unwrap_or_default();
        if let Some(l) = locks.first() {
            let is_me = l.owner_device == self.cfg.device_id;
            self.state.set_lock_state(
                rel.as_str(),
                Some(&l.owner_user),
                Some(&l.owner_device),
                Some(l.expires_at),
                is_me,
            )?;
            enforce_readonly(&fs, !is_me)?;
            if !is_me && !matches!(previous_state, "LOCAL_MODIFIED" | "CONFLICT" | "ERROR") {
                self.state
                    .set_sync_state(rel.as_str(), "LOCKED_OTHER", None)?;
            } else if previous_state == "LOCKED_OTHER" {
                self.state.set_sync_state(rel.as_str(), "SYNCED", None)?;
            }
        } else {
            self.state
                .set_lock_state(rel.as_str(), None, None, None, false)?;
            if previous_state == "LOCKED_OTHER" {
                self.state.set_sync_state(rel.as_str(), "SYNCED", None)?;
            }
            // Tracked files are writable only while this device holds the
            // lease. New, untracked files remain writable until first check-in.
            let tracked = previous.as_ref().is_some_and(|f| f.synced_version > 0);
            enforce_readonly(&fs, tracked)?;
        }
        Ok(())
    }

    // ---------- locks (IPC-facing) ----------

    pub async fn lock_files(&self, paths: &[String], ttl_secs: Option<u64>) -> LockBatchResult {
        tracing::info!(paths = ?paths, "explicit lock request from client");
        let _guard = self.lock_actions.lock().await;
        self.lock_files_inner(paths, ttl_secs, "explicit").await
    }

    pub(crate) async fn lock_files_inner(
        &self,
        paths: &[String],
        ttl_secs: Option<u64>,
        source: &'static str,
    ) -> LockBatchResult {
        let ttl = ttl_secs.unwrap_or(self.cfg.lock_ttl_secs);
        match self
            .client
            .locks_acquire(paths, &self.cfg.device_id, ttl)
            .await
        {
            Ok(resp) => {
                let mut results = Vec::new();
                for r in resp.results {
                    let granted = r.status == "granted";
                    tracing::info!(
                        path = %r.path,
                        source,
                        status = %r.status,
                        "lock acquire result"
                    );
                    if granted {
                        self.auto_lock_suppressed.lock().await.remove(&r.path);
                    }
                    let fs = self
                        .cfg
                        .vault_path
                        .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                    let permission_error = set_writable(&fs, granted)
                        .err()
                        .map(|e| format!("could not update file permissions: {e}"));
                    if permission_error.is_some() {
                        tracing::warn!(path = %r.path, "{}", permission_error.as_deref().unwrap_or_default());
                    }
                    // ensure local_files row exists for status reporting
                    if self.state.get_file(&r.path).ok().flatten().is_none() {
                        let _ = self.state.upsert_local_file(&LocalFile {
                            rel_path: r.path.clone(),
                            sync_state: if granted {
                                "SYNCED".into()
                            } else {
                                "LOCKED_OTHER".into()
                            },
                            ..Default::default()
                        });
                    }
                    let local_status = if granted && permission_error.is_some() {
                        LockStatus::Error
                    } else {
                        match r.status.as_str() {
                            "granted" => LockStatus::Granted,
                            "conflict" => LockStatus::Conflict,
                            _ => LockStatus::Error,
                        }
                    };
                    self.state
                        .set_lock_state(
                            &r.path,
                            r.locked_by.as_deref(),
                            None,
                            r.expires_at,
                            granted,
                        )
                        .ok();
                    results.push(LockResultDto {
                        path: r.path,
                        status: local_status,
                        locked_by: r.locked_by,
                        expires_at: r.expires_at,
                        message: permission_error.or(r.message),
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
        // Wait for an in-flight new-file auto-lock + first commit to finish
        // before releasing, so a delayed watcher task cannot reacquire after
        // this explicit user action.
        let _guard = self.lock_actions.lock().await;
        {
            let mut suppressed = self.auto_lock_suppressed.lock().await;
            suppressed.extend(paths.iter().cloned());
        }
        // Commit before releasing the lease. If commit fails, keep that file
        // locked so its edits are not silently left only on this device.
        let mut commit_errors = std::collections::HashMap::new();
        let mut releasable = Vec::new();
        for p in paths {
            let commit_result = if commit_if_dirty {
                match RelPath::new(p) {
                    Ok(rel) => {
                        let fs = self.fs_path(&rel);
                        if fs.is_file() {
                            self.commit_file(&rel).await
                        } else {
                            async {
                                let file = self.state.get_file(rel.as_str())?;
                                if file.is_some_and(|file| file.synced_version > 0) {
                                    self.client
                                        .delete_file(rel.as_str(), &self.cfg.device_id)
                                        .await?;
                                }
                                self.state.delete_file_row(rel.as_str())
                            }
                            .await
                        }
                    }
                    Err(e) => Err(e.into()),
                }
            } else {
                Ok(())
            };
            if let Err(e) = can_release_after_commit(commit_if_dirty, commit_result) {
                commit_errors.insert(p.clone(), e.to_string());
                continue;
            }
            releasable.push(p.clone());
        }
        if releasable.is_empty() {
            return UnlockBatchResult {
                results: paths
                    .iter()
                    .map(|p| {
                        let file = self.state.get_file(p).ok().flatten();
                        LockResultDto {
                            path: p.clone(),
                            status: LockStatus::Error,
                            locked_by: Some(self.cfg.username.clone()),
                            expires_at: file.as_ref().and_then(|f| f.lock_expires_at),
                            message: Some(
                                commit_errors
                                    .get(p)
                                    .cloned()
                                    .unwrap_or_else(|| "lock retained".into()),
                            ),
                        }
                    })
                    .collect(),
            };
        }
        let mut local_errors = commit_errors;
        match self
            .client
            .locks_release(&releasable, &self.cfg.device_id)
            .await
        {
            Ok(resp) => {
                let mut out = Vec::with_capacity(paths.len());
                for r in resp.results {
                    let released = r.status == "released";
                    tracing::info!(path = %r.path, status = %r.status, "lock release result");
                    if released {
                        // clear local lock bookkeeping so status/UI updates
                        if let Err(e) = self.state.set_lock_state(&r.path, None, None, None, false)
                        {
                            tracing::warn!(path = %r.path, "failed to clear local lock state: {e}");
                        }
                        // Check-in completed and the lease is gone. Require a
                        // new lock before this local file can be edited again.
                        let fs = self
                            .cfg
                            .vault_path
                            .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                        if let Err(e) = enforce_readonly(&fs, true) {
                            tracing::warn!(path = %r.path, "failed to make unlocked file read-only: {e}");
                            local_errors.insert(
                                r.path.clone(),
                                format!("lock released, but file could not be made read-only: {e}"),
                            );
                        }
                    }
                    let status = if released && !local_errors.contains_key(&r.path) {
                        LockStatus::Released
                    } else {
                        LockStatus::Error
                    };
                    let message = local_errors.remove(&r.path).or(r.message);
                    out.push(LockResultDto {
                        path: r.path,
                        status,
                        locked_by: None,
                        expires_at: None,
                        message,
                    });
                }
                out.extend(
                    local_errors
                        .into_iter()
                        .map(|(path, message)| LockResultDto {
                            path,
                            status: LockStatus::Error,
                            locked_by: Some(self.cfg.username.clone()),
                            expires_at: None,
                            message: Some(message),
                        }),
                );
                UnlockBatchResult { results: out }
            }
            Err(e) => {
                let mut results: Vec<_> = releasable
                    .iter()
                    .map(|p| LockResultDto {
                        path: p.clone(),
                        status: LockStatus::Error,
                        locked_by: None,
                        expires_at: None,
                        message: Some(e.to_string()),
                    })
                    .collect();
                results.extend(
                    local_errors
                        .into_iter()
                        .map(|(path, message)| LockResultDto {
                            path,
                            status: LockStatus::Error,
                            locked_by: Some(self.cfg.username.clone()),
                            expires_at: None,
                            message: Some(message),
                        }),
                );
                UnlockBatchResult { results }
            }
        }
    }

    pub async fn force_unlock(&self, path: &str, _reason: &str) -> OperationResult {
        match self.client.force_unlock(path, _reason).await {
            Ok(true) => OperationResult::ok("force unlocked"),
            Ok(false) => OperationResult::err("no active lock"),
            Err(e) => OperationResult::err(e.to_string()),
        }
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
        let refreshed = self
            .client
            .locks_heartbeat(&mine, &self.cfg.device_id, self.cfg.lock_ttl_secs)
            .await?;
        self.refresh_all_lock_states().await?;
        Ok(refreshed)
    }
}

#[cfg(test)]
mod tests {
    use super::can_release_after_commit;

    #[test]
    fn unlock_keeps_lock_when_requested_commit_fails() {
        let result = can_release_after_commit(true, Err(anyhow::anyhow!("upload failed")));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("commit failed; lock retained"));
        assert!(error.contains("upload failed"));
    }

    #[test]
    fn explicit_unlock_without_commit_can_release() {
        assert!(can_release_after_commit(false, Err(anyhow::anyhow!("ignored"))).is_ok());
    }
}
