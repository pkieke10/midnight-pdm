use super::fs::{directory, regular, sync_dir, write_json, Mount};
use super::objects::{check_size, Chunk, Kind, Objects, References};
use super::{snapshot_dirs, Locked, Repository};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::{fs, path::Path};

type Orphans = HashMap<String, i64>;

#[derive(Debug, Default, Serialize)]
pub struct GcReport {
    pub dry_run: bool,
    pub unreferenced_objects: u64,
    pub grace_objects: u64,
    pub eligible_objects: u64,
    pub eligible_bytes: u64,
    pub removed_objects: u64,
    pub removed_bytes: u64,
}

impl Repository {
    pub fn gc(&self, dry_run: bool) -> Result<GcReport> {
        let result = (|| -> Result<_> {
            let mut report = GcReport {
                dry_run,
                ..GcReport::default()
            };
            if let Some(locked) = self.lock(false)? {
                if directory(&locked.root)? {
                    locked.collect_garbage(dry_run, self.grace_secs, &mut report)?;
                }
            }
            Ok(report)
        })();
        match &result {
            Ok(report) => tracing::info!(?report, "backup garbage collection complete"),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "backup garbage collection failed")
            }
        }
        result
    }
}

impl Locked {
    fn read_grace(&self) -> Result<Orphans> {
        let path = self.root.join("gc-grace.json");
        if regular(&path)?.is_none() {
            return Ok(HashMap::new());
        }
        let grace: Orphans = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            grace.iter().all(|(key, at)| {
                key.split_once(':').is_some_and(|(kind, hash)| {
                    matches!(kind, "chunk" | "manifest") && super::valid_hash(hash)
                }) && *at >= 0
            }),
            "invalid garbage collection grace record"
        );
        Ok(grace)
    }

    pub(super) fn clear_grace_for_reused(&self, refs: &References) -> Result<()> {
        let mut grace = self.read_grace()?;
        let old = grace.len();
        grace.retain(|key, _| match key.split_once(':') {
            Some(("chunk", hash)) => !refs.chunks.contains_key(hash),
            Some(("manifest", hash)) => !refs.manifests.contains_key(hash),
            _ => false,
        });
        if old != grace.len() {
            write_json(&self.root.join("gc-grace.json"), &grace)?;
        }
        Ok(())
    }

    fn collect_garbage(&self, dry_run: bool, grace_secs: i64, report: &mut GcReport) -> Result<()> {
        let dirs = snapshot_dirs(&self.root)?;
        ensure!(
            directory(&self.root.join("snapshots"))?,
            "snapshot directory missing; refusing garbage collection"
        );
        Mount::at(&self.root)?.check(&self.root.join("snapshots"))?;
        let objects = Objects::managed(&self.root)?;
        let mut live_chunks: HashMap<String, Chunk> = HashMap::new();
        let mut live_manifests = std::collections::HashSet::new();

        // Finish the entire mark phase before modifying any file. A damaged
        // database, manifest, or missing retained object aborts reclamation.
        for (_, id) in dirs {
            let target = self.target(&id)?;
            let refs = target
                .refs(&target.database, false)
                .with_context(|| format!("reading references for {id}"))?;
            for hash in refs.manifests.keys() {
                objects.manifest(hash, &refs)?;
                live_manifests.insert(hash.clone());
            }
            for (hash, chunk) in refs.chunks {
                match live_chunks.entry(hash) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        ensure!(
                            entry.get() == &chunk,
                            "conflicting chunk metadata for {}",
                            entry.key()
                        );
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let hash = entry.key();
                        let path = objects.path(Kind::Chunk, hash)?;
                        ensure!(
                            check_size(&path, chunk.stored)?,
                            "missing retained chunk {hash}"
                        );
                        entry.insert(chunk);
                    }
                }
            }
        }

        let prior = self.read_grace()?;
        let mut remaining = HashMap::new();
        let mut expired = Vec::new();
        let now = crate::db::now();
        for kind in [Kind::Chunk, Kind::Manifest] {
            objects.inventory(kind, |hash, path, metadata| {
                let key = if let Some(hash) = hash {
                    let live = match kind {
                        Kind::Chunk => live_chunks.contains_key(hash),
                        Kind::Manifest => live_manifests.contains(hash),
                    };
                    if live {
                        return Ok(());
                    }
                    Some(format!("{}:{hash}", kind.label()))
                } else {
                    None // An unpublished temporary file cannot be referenced.
                };
                let since = if let Some(key) = &key {
                    let since = prior.get(key).copied().unwrap_or(now).min(now);
                    remaining.insert(key.clone(), since);
                    since
                } else {
                    use std::time::UNIX_EPOCH;
                    metadata
                        .modified()
                        .ok()
                        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                        .and_then(|age| i64::try_from(age.as_secs()).ok())
                        .unwrap_or(now)
                        .min(now)
                };
                report.unreferenced_objects += 1;
                if now - since >= grace_secs {
                    report.eligible_objects += 1;
                    report.eligible_bytes += metadata.len();
                    expired.push((key, path.to_path_buf(), metadata.len()));
                } else {
                    report.grace_objects += 1;
                }
                Ok(())
            })?;
        }
        if dry_run {
            return Ok(());
        }
        // Persist observations before unlinking. If interrupted, the next
        // pass re-marks and ignores records whose objects have disappeared.
        let state = self.root.join("gc-grace.json");
        if remaining != prior {
            write_json(&state, &remaining)?;
        }
        for (key, path, bytes) in expired {
            remove_object(&path)?;
            if let Some(key) = key {
                remaining.remove(&key);
            }
            report.removed_objects += 1;
            report.removed_bytes += bytes;
        }
        if report.removed_objects != 0 {
            write_json(&state, &remaining)?;
        }
        super::cleanup_staging(&self.root.join("snapshots"))?;
        Ok(())
    }
}

fn remove_object(path: &Path) -> Result<()> {
    fs::remove_file(path)?;
    sync_dir(path.parent().context("object path has no parent")?)
}
