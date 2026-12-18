//! Lock/lease management: acquire, release, heartbeat, force-unlock,
//! local lock-state refresh.

use super::*;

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
                    let fs = self
                        .cfg
                        .vault_path
                        .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                    if granted {
                        let _ = set_writable(&fs, true);
                    } else {
                        let _ = set_writable(&fs, false);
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
                        let _ = self.state.set_lock_state(&r.path, None, None, None, false);
                        // restore write access — we owned the lock
                        let fs = self
                            .cfg
                            .vault_path
                            .join(r.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                        let _ = set_writable(&fs, true);
                    }
                    out.push(LockResultDto {
                        path: r.path,
                        status: if released {
                            LockStatus::Released
                        } else {
                            LockStatus::Error
                        },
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
