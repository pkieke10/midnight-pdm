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
    pub(crate) async fn refresh_lock_state(&self, rel: &RelPath) -> Result<()> {
        let locks = self
            .client
            .locks_list(Some(&[rel.as_str().to_string()]))
            .await?;
        let fs = self.fs_path(rel);
        let previous_state = self
            .state
            .get_file(rel.as_str())?
            .map(|f| f.sync_state)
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
            if !is_me {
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
            // A released lock must make the local file writable again so
            // later remote versions can replace it (notably on Windows,
            // where replacing a read-only file fails).
            enforce_readonly(&fs, false)?;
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
                    Ok(rel) => self.commit_file(&rel).await,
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
        match self.client.locks_release(&releasable).await {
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
                        // restore write access — we owned the lock
                        let fs = self
                            .cfg
                            .vault_path
                            .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                        if let Err(e) = set_writable(&fs, true) {
                            tracing::warn!(path = %r.path, "failed to make unlocked file writable: {e}");
                            local_errors.insert(
                                r.path.clone(),
                                format!("lock released, but file permissions could not be restored: {e}"),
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
        self.client
            .locks_heartbeat(&mine, &self.cfg.device_id, self.cfg.lock_ttl_secs)
            .await
            .map_err(Into::into)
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
