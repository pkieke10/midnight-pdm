//! Bounded, cached administrator storage inventory.

mod platform;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use pdm_core::manifest::Manifest;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::backup::{
    is_link, readonly, resolved, sqlite_sidecar, valid_hash, CreateFailure, Repository,
    SnapshotEntry, REPOSITORY_DIR,
};
use crate::{config::ServerConfig, db::now};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Level {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Filesystem {
    path: PathBuf,
    capacity_bytes: u64,
    available_bytes: u64,
    used_percent: f64,
    level: Level,
    #[serde(skip)]
    identity: String,
}

impl Filesystem {
    fn from_capacity(path: PathBuf, stats: platform::Capacity, warning: u8, critical: u8) -> Self {
        let used = stats.total.saturating_sub(stats.available);
        // Use integer arithmetic for threshold decisions at exact boundaries.
        let level = if stats.total == 0 {
            Level::Normal
        } else if u128::from(used) * 100 >= u128::from(critical) * u128::from(stats.total) {
            Level::Critical
        } else if u128::from(used) * 100 >= u128::from(warning) * u128::from(stats.total) {
            Level::Warning
        } else {
            Level::Normal
        };
        let used_percent = if stats.total == 0 {
            0.0
        } else {
            100.0 * used as f64 / stats.total as f64
        };
        Self {
            path,
            capacity_bytes: stats.total,
            available_bytes: stats.available,
            used_percent,
            level,
            identity: stats.identity,
        }
    }

    fn get(path: &Path, cfg: &ServerConfig) -> Result<Self> {
        let path = resolved(path)?;
        let stats = platform::capacity(&path)?;
        Ok(Self::from_capacity(
            path,
            stats,
            cfg.storage_warning_percent,
            cfg.storage_critical_percent,
        ))
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct VaultStorage {
    vault_id: String,
    name: String,
    file_count: u64,
    revision_count: u64,
    current_logical_bytes: u64,
    referenced_chunk_bytes: u64,
    history_chunk_bytes: u64,
    last_modified_at: Option<i64>,
}

#[derive(Default)]
struct ChunkSize {
    raw: u64,
    stored: u64,
}

#[derive(Default)]
struct Catalog {
    vaults: Vec<VaultStorage>,
    revisions_bytes: u64,
    chunks: HashMap<String, ChunkSize>,
    vault_chunks: HashMap<String, HashSet<String>>,
    current_manifests: Vec<(String, String)>,
    manifests: HashSet<String>,
}

fn catalog(conn: &Connection) -> Result<Catalog> {
    // Hold a consistent WAL view only while loading metadata into memory.
    let tx = conn.unchecked_transaction()?;
    let mut catalog = Catalog::default();
    {
        let mut stmt = tx.prepare(
            "WITH current AS (
                SELECT f.vault_id, COUNT(*) AS files, SUM(v.file_size) AS bytes
                FROM files f LEFT JOIN file_versions v ON
                    v.vault_id=f.vault_id AND v.rel_path=f.rel_path AND v.version=f.latest_version
                WHERE f.is_deleted=0
                GROUP BY f.vault_id
            ), versions AS (
                SELECT vault_id, COUNT(*) AS revisions, SUM(file_size) AS bytes FROM file_versions GROUP BY vault_id
            ), modified AS (
                SELECT vault_id, MAX(updated_at) AS updated_at FROM files GROUP BY vault_id
            )
            SELECT v.id, v.name, COALESCE(c.files,0), COALESCE(r.revisions,0),
                COALESCE(c.bytes,0), m.updated_at, COALESCE(r.bytes,0)
            FROM vaults v LEFT JOIN current c ON v.id=c.vault_id
                LEFT JOIN versions r ON v.id=r.vault_id LEFT JOIN modified m ON v.id=m.vault_id
            ORDER BY v.name"
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            catalog.vaults.push(VaultStorage {
                vault_id: row.get(0)?,
                name: row.get(1)?,
                file_count: row.get(2)?,
                revision_count: row.get(3)?,
                current_logical_bytes: row.get(4)?,
                last_modified_at: row.get(5)?,
                ..VaultStorage::default()
            });
            catalog.revisions_bytes += row.get::<_, u64>(6)?;
        }
    }
    {
        let mut stmt = tx.prepare("SELECT chunk_hash, raw_size, stored_size FROM chunks")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            catalog.chunks.insert(
                row.get(0)?,
                ChunkSize {
                    raw: row.get(1)?,
                    stored: row.get(2)?,
                },
            );
        }
    }
    {
        let mut stmt = tx.prepare("SELECT vault_id, chunk_hash FROM vault_chunks")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            catalog
                .vault_chunks
                .entry(row.get(0)?)
                .or_default()
                .insert(row.get(1)?);
        }
    }
    {
        let mut stmt = tx.prepare("SELECT DISTINCT vault_id, latest_manifest FROM files WHERE is_deleted=0 AND latest_manifest IS NOT NULL")?;
        catalog.current_manifests = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = tx.prepare("SELECT DISTINCT manifest_hash FROM file_versions")?;
        catalog.manifests = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
    }
    tx.commit()?;
    Ok(catalog)
}

#[derive(Clone, Debug, Default, Serialize)]
struct Reconciliation {
    indexed_chunk_bytes: u64,
    indexed_chunks: u64,
    orphan_chunks: u64,
    orphan_chunk_bytes: u64,
    missing_chunks: u64,
    mismatched_chunks: u64,
    missing_manifests: u64,
    orphan_manifests: u64,
    invalid_current_manifests: u64,
    unindexed_vault_links: u64,
    other_object_bytes: u64,
    temporary_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Overview {
    refreshed_at: i64,
    primary_filesystems: Vec<Filesystem>,
    backup_filesystem: Option<Filesystem>,
    separate_backup_filesystem: Option<bool>,
    primary_bytes: u64,
    backup_repository_bytes: Option<u64>,
    database_bytes: u64,
    manifest_bytes: u64,
    physical_chunk_bytes: u64,
    current_logical_bytes: u64,
    retained_revision_logical_bytes: u64,
    compression_savings_bytes: i128,
    deduplication_savings_bytes: i128,
    unique_chunks: u64,
    file_count: u64,
    revision_count: u64,
    vault_count: usize,
    reconciliation: Reconciliation,
    warnings: Vec<String>,
}

impl Overview {
    pub(crate) fn refreshed_at(&self) -> i64 {
        self.refreshed_at
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct BackupInventory {
    pub refreshed_at: i64,
    pub repository_bytes: Option<u64>,
    pub incremental_savings_bytes: Option<u64>,
    pub filesystem: Option<Filesystem>,
    pub error: Option<String>,
    pub last_create_error: Option<CreateFailure>,
    pub snapshots: Vec<SnapshotEntry>,
}

#[derive(Debug)]
pub(crate) struct Sample {
    pub overview: Result<Overview>,
    pub vaults: Vec<VaultStorage>,
    pub backups: BackupInventory,
}

pub(crate) fn collect(cfg: &ServerConfig) -> Sample {
    let refreshed_at = now();
    let mut warnings = Vec::new();
    let mut primary_filesystems = Vec::new();
    let paths = [
        cfg.data_dir.clone(),
        cfg.resolved_blobs_dir(),
        cfg.resolved_sqlite_path(),
    ];
    for (index, path) in paths.iter().enumerate() {
        let probe = if index == 2 {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        } else {
            path
        };
        if index == 1 && !probe.exists() {
            continue;
        }
        match Filesystem::get(probe, cfg) {
            Ok(fs)
                if !primary_filesystems
                    .iter()
                    .any(|other: &Filesystem| other.identity == fs.identity) =>
            {
                primary_filesystems.push(fs)
            }
            Ok(_) => {}
            Err(e) => warnings.push(format!("Capacity for {}: {e:#}", probe.display())),
        }
    }
    let backups = backup_inventory(cfg, refreshed_at);
    if let Some(error) = &backups.error {
        warnings.push(error.clone());
    }
    let inputs = InventoryInputs {
        refreshed_at,
        primary_filesystems,
        warnings,
        backups: &backups,
    };
    let (overview, vaults) = match primary_inventory(cfg, inputs) {
        Ok((overview, vaults)) => (Ok(overview), vaults),
        Err(error) => (Err(error), Vec::new()),
    };
    Sample {
        overview,
        vaults,
        backups,
    }
}

struct InventoryInputs<'a> {
    refreshed_at: i64,
    primary_filesystems: Vec<Filesystem>,
    warnings: Vec<String>,
    backups: &'a BackupInventory,
}

/// Walk known managed roots only. Directory links and special files are
/// skipped and reported. Disk reconciliation is observational during uploads.
fn scan(path: &Path, visit: &mut impl FnMut(&Path, u64), skipped: &mut u64) -> Result<()> {
    scan_at_depth(path, visit, skipped, 0)
}

fn scan_at_depth(
    path: &Path,
    visit: &mut impl FnMut(&Path, u64),
    skipped: &mut u64,
    depth: usize,
) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_link(&meta) || depth > 16 => *skipped += 1,
        Ok(meta) if meta.is_dir() => {
            for entry in fs::read_dir(path)? {
                scan_at_depth(&entry?.path(), visit, skipped, depth + 1)?;
            }
        }
        Ok(meta) if meta.is_file() => visit(path, meta.len()),
        Ok(_) => *skipped += 1,
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("scanning {}", path.display())),
    }
    Ok(())
}

fn is_temporary_object(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with('.') && (name.contains(".pdm-tmp-") || name.starts_with(".pdm-write-"))
        })
}

fn manifest_key(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    if rel.components().count() != 1 {
        return None;
    }
    let hash = rel.to_str()?.strip_suffix(".json")?;
    valid_hash(hash).then(|| hash.to_owned())
}

fn chunk_key(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts = rel.iter();
    let (a, b, hash) = (
        parts.next()?.to_str()?,
        parts.next()?.to_str()?,
        parts.next()?.to_str()?,
    );
    (parts.next().is_none() && valid_hash(hash) && &hash[..2] == a && &hash[2..4] == b)
        .then(|| hash.to_owned())
}

fn file_len(path: &Path) -> Result<u64> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(meta.len()),
        Ok(_) => anyhow::bail!("expected file at {}", path.display()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn separate_filesystem(primary: &[Filesystem], backup: Option<&Filesystem>) -> Option<bool> {
    let backup = backup?;
    (!primary.is_empty()).then(|| primary.iter().all(|fs| fs.identity != backup.identity))
}

fn primary_inventory(
    cfg: &ServerConfig,
    inputs: InventoryInputs<'_>,
) -> Result<(Overview, Vec<VaultStorage>)> {
    let InventoryInputs {
        refreshed_at,
        primary_filesystems,
        mut warnings,
        backups,
    } = inputs;
    let db_path = cfg.resolved_sqlite_path();
    let mut catalog = catalog(&readonly(&resolved(&db_path)?)?)?;
    let database_bytes = file_len(&db_path)?
        + file_len(&sqlite_sidecar(&db_path, "-wal"))?
        + file_len(&sqlite_sidecar(&db_path, "-shm"))?
        + file_len(&sqlite_sidecar(&db_path, "-journal"))?;
    let blobs = resolved(&cfg.resolved_blobs_dir())?;
    let manifests = resolved(&cfg.manifests_dir())?;
    let mut skipped = 0;
    let mut stats = Reconciliation {
        indexed_chunk_bytes: catalog.chunks.values().map(|chunk| chunk.stored).sum(),
        indexed_chunks: catalog.chunks.len() as u64,
        ..Reconciliation::default()
    };
    let mut physical_chunks = HashMap::new();
    scan(
        &blobs,
        &mut |path, size| {
            if let Some(hash) = chunk_key(&blobs, path) {
                match catalog.chunks.get(&hash) {
                    Some(chunk) if chunk.stored != size => stats.mismatched_chunks += 1,
                    None => {
                        stats.orphan_chunks += 1;
                        stats.orphan_chunk_bytes += size;
                    }
                    _ => {}
                }
                physical_chunks.insert(hash, size);
            } else {
                stats.other_object_bytes += size;
                if is_temporary_object(path) {
                    stats.temporary_bytes += size;
                }
            }
        },
        &mut skipped,
    )?;
    stats.missing_chunks = catalog
        .chunks
        .keys()
        .filter(|h| !physical_chunks.contains_key(*h))
        .count() as u64;
    let mut manifest_bytes = 0;
    scan(
        &manifests,
        &mut |path, size| {
            manifest_bytes += size;
            if is_temporary_object(path) {
                stats.temporary_bytes += size;
            }
            if let Some(hash) = manifest_key(&manifests, path) {
                if !catalog.manifests.remove(&hash) {
                    stats.orphan_manifests += 1;
                }
            }
        },
        &mut skipped,
    )?;
    stats.missing_manifests = catalog.manifests.len() as u64;
    if skipped != 0 {
        warnings.push(format!(
            "Skipped {skipped} links or special files in primary storage"
        ));
    }

    let mut current: HashMap<String, HashSet<String>> = HashMap::new();
    for (vault, hash) in catalog.current_manifests {
        let manifest = valid_hash(&hash)
            .then(|| manifests.join(format!("{hash}.json")))
            .and_then(|path| {
                fs::symlink_metadata(&path)
                    .ok()
                    .filter(|m| m.is_file() && !is_link(m))?;
                let bytes = fs::read(path).ok()?;
                (pdm_core::hash::blake3_hex(&bytes) == hash).then_some(())?;
                serde_json::from_slice::<Manifest>(&bytes).ok()
            });
        if let Some(manifest) = manifest {
            let set = current.entry(vault).or_default();
            set.extend(manifest.chunks.into_iter().map(|chunk| chunk.hash));
        } else {
            stats.invalid_current_manifests += 1;
        }
    }
    let mut unique = HashSet::new();
    for vault in &mut catalog.vaults {
        let active = current.remove(&vault.vault_id).unwrap_or_default();
        let mut all = catalog
            .vault_chunks
            .remove(&vault.vault_id)
            .unwrap_or_default();
        stats.unindexed_vault_links += active.difference(&all).count() as u64;
        all.extend(active.iter().cloned());
        vault.referenced_chunk_bytes = all
            .iter()
            .filter_map(|hash| physical_chunks.get(hash))
            .sum();
        vault.history_chunk_bytes = all
            .difference(&active)
            .filter_map(|hash| physical_chunks.get(hash))
            .sum();
        unique.extend(all);
    }
    let (referenced_raw, referenced_stored) = unique
        .iter()
        .filter_map(|hash| catalog.chunks.get(hash))
        .fold((0i128, 0i128), |(raw, stored), c| {
            (raw + i128::from(c.raw), stored + i128::from(c.stored))
        });
    let physical_chunk_bytes: u64 = physical_chunks.values().sum();
    let separate = separate_filesystem(&primary_filesystems, backups.filesystem.as_ref());
    Ok((
        Overview {
            refreshed_at,
            primary_filesystems,
            backup_filesystem: backups.filesystem.clone(),
            separate_backup_filesystem: separate,
            primary_bytes: database_bytes
                + manifest_bytes
                + physical_chunk_bytes
                + stats.other_object_bytes,
            backup_repository_bytes: backups.repository_bytes,
            database_bytes,
            manifest_bytes,
            physical_chunk_bytes,
            current_logical_bytes: catalog.vaults.iter().map(|v| v.current_logical_bytes).sum(),
            retained_revision_logical_bytes: catalog.revisions_bytes,
            compression_savings_bytes: referenced_raw - referenced_stored,
            deduplication_savings_bytes: i128::from(catalog.revisions_bytes) - referenced_raw,
            unique_chunks: physical_chunks.len() as u64,
            file_count: catalog.vaults.iter().map(|v| v.file_count).sum(),
            revision_count: catalog.vaults.iter().map(|v| v.revision_count).sum(),
            vault_count: catalog.vaults.len(),
            reconciliation: stats,
            warnings,
        },
        catalog.vaults,
    ))
}

pub(crate) fn backup_inventory(cfg: &ServerConfig, refreshed_at: i64) -> BackupInventory {
    let mut inventory = BackupInventory {
        refreshed_at,
        ..BackupInventory::default()
    };
    let Some(configured) = &cfg.backup_destination_dir else {
        return inventory;
    };
    let result = (|| -> Result<()> {
        let dest = resolved(configured)?;
        let capacity = if fs::metadata(&dest).is_ok_and(|meta| meta.is_dir()) {
            Filesystem::get(&dest, cfg)
        } else {
            Err(anyhow::anyhow!(
                "{} is not an available directory",
                dest.display()
            ))
        };
        let repo = Repository::from_config(cfg)?;
        if let Ok(fs) = &capacity {
            inventory.filesystem = Some(fs.clone());
        }
        inventory.snapshots = repo.list()?;
        inventory.last_create_error = repo.last_create_error()?;
        capacity?;
        let root = dest.join(REPOSITORY_DIR);
        let blobs = root.join("blobs");
        let manifests = root.join("manifests");
        let mut total = 0u64;
        let mut objects = 0u64;
        let mut skipped = 0;
        scan(
            &root,
            &mut |path, bytes| {
                total += bytes;
                if chunk_key(&blobs, path).is_some() || manifest_key(&manifests, path).is_some() {
                    objects += bytes;
                }
            },
            &mut skipped,
        )?;
        inventory.repository_bytes = Some(total);
        let full_copies = inventory
            .snapshots
            .iter()
            .filter_map(|entry| entry.snapshot.as_ref())
            .map(|s| s.copied_bytes.saturating_add(s.reused_bytes))
            .fold(0u64, u64::saturating_add);
        inventory.incremental_savings_bytes = Some(full_copies.saturating_sub(objects));
        if skipped > 0 {
            inventory.error = Some(format!(
                "Skipped {skipped} links or special files in backup storage"
            ));
        }
        Ok(())
    })();
    if let Err(error) = result {
        inventory.error = Some(format!("Backup destination unavailable: {error:#}"));
    }
    inventory
}
