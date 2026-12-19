//! Local, independently stored SQLite and CAS snapshots.

mod fs;
mod gc;
mod objects;
#[cfg(test)]
pub(crate) mod tests;

use anyhow::{ensure, Context, Result};
use pdm_core::hash::{blake3_hex, file_hash};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::fs::{self as disk, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

use crate::{config::ServerConfig, db::now};
use fs::{create_dir, directory, metadata, regular, required, sync_dir, write_bytes, write_json};
use objects::{check_size, verify_chunk, Kind, Objects, References};

pub(crate) use fs::{is_link, resolved, sqlite_sidecar};
pub use gc::GcReport;
pub(crate) use objects::valid_hash;

const FORMAT: u32 = 1;
pub(crate) const REPOSITORY_DIR: &str = "backup-repository";
const REPOSITORY_HEADER: &[u8] = b"midnight-pdm-backup-v1\n";

#[derive(Debug, thiserror::Error)]
#[error("another backup repository operation is running")]
pub struct Busy;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: String,
    pub format_version: u32,
    pub created_at: i64,
    pub completed_at: i64,
    pub database_bytes: u64,
    pub database_hash: String,
    pub duration_ms: u64,
    pub copied_bytes: u64,
    pub reused_bytes: u64,
    pub new_chunks: u64,
    pub existing_chunks: u64,
    pub new_manifests: u64,
    pub existing_manifests: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CreateFailure {
    pub at: i64,
    pub message: String,
}

impl CreateFailure {
    pub(crate) fn new(error: &anyhow::Error) -> Self {
        Self {
            at: now(),
            message: format!("{error:#}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verification {
    pub at: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotEntry {
    pub id: String,
    pub created_at: i64,
    pub snapshot: Option<Snapshot>,
    pub verification: Option<Verification>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Repository {
    primary: Vec<PathBuf>,
    database: PathBuf,
    blobs: PathBuf,
    manifests: PathBuf,
    destination: PathBuf,
    retain: usize,
    grace_secs: i64,
}

struct Locked {
    _lock: File,
    root: PathBuf,
    destination: PathBuf,
}

pub(crate) fn readonly(path: &Path) -> Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .with_context(|| format!("opening {}", path.display()))
}

fn online_backup(source: &Path, destination: &Path) -> Result<()> {
    let src = readonly(source)?;
    // Pin a WAL read snapshot, preventing a moving source from restarting
    // a stepped backup indefinitely. This connection is dropped before CAS I/O.
    src.execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;")?;
    let mut dst = Connection::open(destination)?;
    {
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
        backup.run_to_completion(256, Duration::from_millis(2), None)?;
    }
    dst.pragma_update(None, "journal_mode", "DELETE")?;
    dst.close().map_err(|(_, error)| error)?;
    File::options().write(true).open(destination)?.sync_all()?;
    Ok(())
}

fn check_database(path: &Path) -> Result<()> {
    required(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        ensure!(
            metadata(&sqlite_sidecar(path, suffix))?.is_none(),
            "unexpected SQLite sidecar for {}",
            path.display()
        );
    }
    Ok(())
}

fn verify_sqlite(db: &Connection, full: bool) -> Result<()> {
    let pragma = if full {
        "PRAGMA integrity_check(1)"
    } else {
        "PRAGMA quick_check(1)"
    };
    let result: String = db.query_row(pragma, [], |row| row.get(0))?;
    ensure!(result == "ok", "SQLite integrity check failed: {result}");
    Ok(())
}

fn snapshot_time(id: &str, legacy: bool) -> Option<i64> {
    let mut parts = id.strip_prefix("snapshot-")?.split('-');
    let timestamp = parts.next()?;
    if timestamp.is_empty() || !timestamp.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let time = timestamp.parse::<i64>().ok()?;
    let suffix = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if legacy {
        if let Some(s) = suffix {
            s.parse::<u32>().ok()?;
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
    } else if !suffix.is_some_and(is_uuid) {
        return None;
    }
    Some(time)
}

fn is_uuid(s: &str) -> bool {
    s.len() == 32 && Uuid::parse_str(s).is_ok()
}

fn object_counts(snapshot: &Snapshot) -> Result<(u64, u64)> {
    Ok((
        snapshot
            .new_chunks
            .checked_add(snapshot.existing_chunks)
            .context("invalid chunk count")?,
        snapshot
            .new_manifests
            .checked_add(snapshot.existing_manifests)
            .context("invalid manifest count")?,
    ))
}

fn read_snapshot(dir: &Path, id: &str) -> Result<Snapshot> {
    ensure!(directory(dir)?, "snapshot {id} does not exist");
    let marker = dir.join("COMPLETE");
    let metadata = dir.join("snapshot.json");
    required(&marker)?;
    required(&metadata)?;
    let bytes = disk::read(metadata)?;
    ensure!(
        disk::read_to_string(marker)?.trim() == blake3_hex(&bytes),
        "invalid completion marker for {id}"
    );
    let s: Snapshot = serde_json::from_slice(&bytes)?;
    ensure!(
        s.format_version == FORMAT
            && s.id == id
            && snapshot_time(id, false).map(|nanos| nanos / 1_000_000_000) == Some(s.created_at)
            && s.completed_at >= s.created_at
            && valid_hash(&s.database_hash),
        "invalid or unsupported snapshot metadata for {id}"
    );
    object_counts(&s)?;
    Ok(s)
}

fn snapshot_dirs(root: &Path) -> Result<Vec<(i64, String)>> {
    let dir = root.join("snapshots");
    if !directory(&dir)? {
        return Ok(Vec::new());
    }
    let mut snapshots = Vec::new();
    for entry in disk::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().into_string().unwrap_or_default();
        if name.starts_with("snapshot-") {
            let at = snapshot_time(&name, false)
                .with_context(|| format!("unrecognized snapshot directory {name:?}"))?;
            snapshots.push((at, name));
        }
    }
    snapshots.sort_unstable();
    Ok(snapshots)
}

impl Repository {
    pub fn from_config(config: &ServerConfig) -> Result<Self> {
        ensure!(
            config.db_driver == "sqlite" && config.blob_backend == "local",
            "backups require SQLite and local object storage"
        );
        Ok(Self {
            primary: vec![
                config.data_dir.clone(),
                config.resolved_sqlite_path(),
                config.resolved_blobs_dir(),
                config.manifests_dir(),
            ],
            database: config.resolved_sqlite_path(),
            blobs: config.resolved_blobs_dir(),
            manifests: config.manifests_dir(),
            destination: config
                .backup_destination_dir
                .clone()
                .context("backup.destination_dir is unconfigured")?,
            retain: config.retain_snapshots,
            grace_secs: config.backup_gc_grace_hours as i64 * 3600,
        })
    }

    fn destination(&self) -> Result<PathBuf> {
        let path = resolved(&self.destination)?;
        for primary in &self.primary {
            let primary = resolved(primary)?;
            ensure!(
                !fs::overlaps(&path, &primary),
                "backup destination {} overlaps primary storage {}",
                path.display(),
                primary.display()
            );
            #[cfg(unix)]
            if let (Ok(dest), Ok(source)) = (disk::metadata(&path), disk::metadata(&primary)) {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    (dest.dev(), dest.ino()) != (source.dev(), source.ino()),
                    "backup destination aliases primary storage"
                );
            }
        }
        Ok(path)
    }

    fn lock(&self, initialize: bool) -> Result<Option<Locked>> {
        let destination = self.destination()?;
        if initialize {
            create_dir(&destination)?;
        }
        if !directory(&destination)? {
            return Ok(None);
        }
        let lock_path = destination.join(".pdm-backup.lock");
        regular(&lock_path)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(Busy.into()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }

        let root = destination.join(REPOSITORY_DIR);
        let locked = Locked {
            _lock: lock,
            root,
            destination,
        };
        if initialize {
            locked.initialize()?;
        } else if directory(&locked.root)? {
            fs::Mount::at(&locked.destination)?.check(&locked.root)?;
            check_format(&locked.root)?;
        }
        Ok(Some(locked))
    }

    pub fn create(&self) -> Result<Snapshot> {
        let started = Instant::now();
        tracing::info!(destination = %self.destination.display(), "backup started");
        let result = (|| -> Result<_> {
            let locked = self.lock(true)?.context("backup destination unavailable")?;
            let result = self.create_inner(&locked, started);
            let path = locked.root.join("last-create-error.json");
            let record = match &result {
                Err(error) => write_json(&path, &CreateFailure::new(error)),
                Ok(_) => (|| {
                    if regular(&path)?.is_some() {
                        disk::remove_file(&path)?;
                        sync_dir(&locked.root)?;
                    }
                    Ok(())
                })(),
            };
            if let Err(error) = record {
                tracing::warn!(%error, "could not update backup failure record");
            }
            result
        })();
        if let Err(error) = &result {
            tracing::error!(destination = %self.destination.display(), error = %format!("{error:#}"), "backup failed");
        }
        result
    }

    pub(crate) fn last_create_error(&self) -> Result<Option<CreateFailure>> {
        let root = self.destination()?.join(REPOSITORY_DIR);
        if !directory(&root)? {
            return Ok(None);
        }
        let path = root.join("last-create-error.json");
        if regular(&path)?.is_none() {
            return Ok(None);
        }
        match disk::read(&path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn create_inner(&self, locked: &Locked, started: Instant) -> Result<Snapshot> {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let created_at = i64::try_from(timestamp / 1_000_000_000)?;
        let snapshots = locked.root.join("snapshots");
        create_dir(&snapshots)?;
        cleanup_staging(&snapshots)?;
        let nonce = Uuid::new_v4().simple();
        let id = format!("snapshot-{timestamp}-{nonce}");
        let stage = snapshots.join(format!(".pending-{nonce}"));
        create_dir(&stage)?;
        let result = (|| -> Result<_> {
            let database = stage.join("pdm.db");
            let source = resolved(&self.database)?;
            required(&source)?;
            online_backup(&source, &database)?;
            let refs = {
                let copy = readonly(&database)?;
                verify_sqlite(&copy, false)?;
                References::read(&copy)?
            };
            let src = Objects::new(resolved(&self.blobs)?, resolved(&self.manifests)?);
            let dst = Objects::managed(&locked.root)?;
            let mut snapshot = Snapshot {
                id: id.clone(),
                format_version: FORMAT,
                created_at,
                completed_at: created_at,
                database_bytes: required(&database)?.len(),
                database_hash: file_hash(&database)?,
                duration_ms: 0,
                copied_bytes: 0,
                reused_bytes: 0,
                new_chunks: 0,
                existing_chunks: 0,
                new_manifests: 0,
                existing_manifests: 0,
            };

            for (hash, chunk) in &refs.chunks {
                let path = dst.path(Kind::Chunk, hash)?;
                if check_size(&path, chunk.stored)? {
                    snapshot.reused_bytes += chunk.stored;
                    snapshot.existing_chunks += 1;
                } else {
                    let path = src.path(Kind::Chunk, hash)?;
                    dst.write_chunk(hash, &path, chunk)?;
                    snapshot.copied_bytes += chunk.stored;
                    snapshot.new_chunks += 1;
                }
            }
            for hash in refs.manifests.keys() {
                if let Some(meta) = regular(&dst.path(Kind::Manifest, hash)?)? {
                    dst.manifest(hash, &refs)?;
                    snapshot.reused_bytes += meta.len();
                    snapshot.existing_manifests += 1;
                } else {
                    let bytes = src.manifest(hash, &refs)?;
                    dst.write_manifest(hash, &bytes)?;
                    snapshot.copied_bytes += bytes.len() as u64;
                    snapshot.new_manifests += 1;
                }
            }
            locked.clear_grace_for_reused(&refs)?;
            snapshot.completed_at = now().max(created_at);
            snapshot.duration_ms = started.elapsed().as_millis() as u64;
            let bytes = serde_json::to_vec(&snapshot)?;
            write_bytes(&stage.join("snapshot.json"), &bytes)?;
            write_bytes(&stage.join("COMPLETE"), blake3_hex(&bytes).as_bytes())?;
            disk::rename(&stage, snapshots.join(&id))?;
            sync_dir(&snapshots)?;
            Ok(snapshot)
        })();
        if result.is_err() && stage.exists() {
            if let Err(error) = discard_snapshot_files(&stage) {
                tracing::warn!(%error, path = %stage.display(), "could not remove backup staging files");
            }
        }
        let s: Snapshot = result?;
        tracing::info!(id = %s.id, duration_ms = s.duration_ms, database_bytes = s.database_bytes,
            bytes_copied = s.copied_bytes, bytes_reused = s.reused_bytes, new_chunks = s.new_chunks,
            existing_chunks = s.existing_chunks, new_manifests = s.new_manifests, existing_manifests = s.existing_manifests,
            "backup snapshot complete");
        if let Err(error) = locked.prune(self.retain, &s.id) {
            tracing::warn!(error = %format!("{error:#}"), "backup retention could not be applied");
        }
        Ok(s)
    }

    pub fn list(&self) -> Result<Vec<SnapshotEntry>> {
        // Listing only reads atomically published metadata. If retention
        // renames a snapshot concurrently, it will disappear at the next refresh.
        let dest = self.destination()?;
        let root = dest.join(REPOSITORY_DIR);
        let mut entries = Vec::new();
        if directory(&root)? {
            check_format(&root)?;
            for (timestamp, id) in snapshot_dirs(&root)? {
                let created_at = timestamp / 1_000_000_000;
                let path = root.join("snapshots").join(&id);
                let (snapshot, error) = match read_snapshot(&path, &id) {
                    Ok(s) => (Some(s), None),
                    Err(_) if !path.exists() => continue, // Concurrent retention.
                    Err(e) => (None, Some(format!("{e:#}"))),
                };
                let verification = if snapshot.is_some() {
                    read_verification(&path.join("verification.json"))?
                } else {
                    None
                };
                entries.push(SnapshotEntry {
                    id,
                    created_at,
                    snapshot,
                    verification,
                    error,
                });
            }
        }
        if directory(&dest)? {
            for entry in disk::read_dir(&dest)? {
                let entry = entry?;
                let id = entry.file_name().into_string().unwrap_or_default();
                if let Some(created_at) = snapshot_time(&id, true) {
                    if !entry.file_type()?.is_dir()
                        || is_link(&disk::symlink_metadata(entry.path())?)
                    {
                        continue;
                    }
                    let error = check_database(&entry.path().join("pdm.db"))
                        .err()
                        .map(|e| format!("{e:#}"));
                    let records = root.join("legacy-verification");
                    let verification = if directory(&records)? {
                        read_verification(&records.join(format!("{id}.json")))?
                    } else {
                        None
                    };
                    entries.push(SnapshotEntry {
                        id,
                        created_at,
                        snapshot: None,
                        verification,
                        error,
                    });
                }
            }
        }
        entries.sort_unstable_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        Ok(entries)
    }

    pub fn verify(&self, id: &str) -> Result<Verification> {
        let result = (|| -> Result<_> {
            let locked = self
                .lock(false)?
                .context("backup destination unavailable")?;
            let mut target = locked.target(id)?;
            if target.snapshot.is_none() {
                // Keep verification records independently of the legacy directory.
                match locked.initialize() {
                    Ok(()) => {
                        target.verification = Some(
                            locked
                                .root
                                .join("legacy-verification")
                                .join(format!("{id}.json")),
                        )
                    }
                    Err(error) => {
                        tracing::warn!(%error, %id, "could not initialize legacy verification storage")
                    }
                }
            }
            let result = target.check(None);
            let verification = Verification {
                at: now(),
                error: result.as_ref().err().map(|e| format!("{e:#}")),
            };
            if let Some(path) = &target.verification {
                let saved = create_dir(path.parent().context("verification path has no parent")?)
                    .and_then(|()| write_json(path, &verification));
                if let Err(error) = saved {
                    tracing::warn!(%error, %id, "could not persist backup verification result");
                }
            }
            result?;
            Ok(verification)
        })();
        match &result {
            Ok(_) => tracing::info!(%id, "backup verified"),
            Err(error) => {
                tracing::warn!(%id, error = %format!("{error:#}"), "backup verification failed")
            }
        }
        result
    }

    pub fn restore(&self, id: &str, destination: &Path) -> Result<()> {
        ensure!(
            metadata(destination)?.is_none(),
            "restore destination already exists"
        );
        let destination = resolved(destination)?;
        let backup = self.destination()?;
        ensure!(
            !fs::overlaps(&backup, &destination),
            "restore destination overlaps backup storage"
        );
        for path in &self.primary {
            ensure!(
                !fs::overlaps(&resolved(path)?, &destination),
                "restore destination overlaps configured primary storage"
            );
        }
        let locked = self
            .lock(false)?
            .context("backup destination unavailable")?;
        let target = locked.target(id)?;
        let parent = destination
            .parent()
            .context("restore destination has no parent")?;
        create_dir(parent)?;
        let staged = tempfile::Builder::new()
            .prefix(".pdm-restore-")
            .tempdir_in(parent)?;
        target.check(Some(staged.path()))?;
        fs::publish_restore(staged.path(), &destination)?;
        tracing::info!(%id, destination = %destination.display(), "backup restored and verified");
        Ok(())
    }
}

fn read_verification(path: &Path) -> Result<Option<Verification>> {
    if regular(path)?.is_none() {
        return Ok(None);
    }
    match disk::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    {
        Some(record) => Ok(Some(record)),
        None => Ok(Some(Verification {
            at: 0,
            error: Some("unreadable verification record".into()),
        })),
    }
}

struct Target {
    database: PathBuf,
    snapshot: Option<Snapshot>,
    objects: Objects,
    verification: Option<PathBuf>,
}

fn check_format(root: &Path) -> Result<()> {
    let version = root.join("FORMAT");
    required(&version)?;
    ensure!(
        disk::read(version)? == REPOSITORY_HEADER,
        "unrecognized repository format at {}",
        root.display()
    );
    Ok(())
}

impl Locked {
    fn initialize(&self) -> Result<()> {
        create_dir(&self.root)?;
        fs::Mount::at(&self.destination)?.check(&self.root)?;
        let version = self.root.join("FORMAT");
        if regular(&version)?.is_none() {
            for entry in disk::read_dir(&self.root)? {
                let entry = entry?;
                let name = entry.file_name();
                ensure!(
                    name.to_str().is_some_and(fs::temporary_name),
                    "unrecognized repository at {}",
                    self.root.display()
                );
                required(&entry.path())?;
                disk::remove_file(entry.path())?;
            }
            write_bytes(&version, REPOSITORY_HEADER)?;
        }
        check_format(&self.root)?;
        create_dir(&self.root.join("snapshots"))?;
        fs::Mount::at(&self.root)?.check(&self.root.join("snapshots"))
    }

    fn target(&self, id: &str) -> Result<Target> {
        if snapshot_time(id, false).is_some() {
            let dir = self.root.join("snapshots");
            let mount = fs::Mount::at(&self.root)?;
            if directory(&dir)? {
                mount.check(&dir)?;
            }
            let dir = dir.join(id);
            if directory(&dir)? {
                mount.check(&dir)?;
            }
            let snapshot = read_snapshot(&dir, id)?;
            return Ok(Target {
                database: dir.join("pdm.db"),
                snapshot: Some(snapshot),
                objects: Objects::managed(&self.root)?,
                verification: Some(dir.join("verification.json")),
            });
        }
        ensure!(
            snapshot_time(id, true).is_some(),
            "invalid snapshot identifier {id:?}"
        );
        let dir = self.destination.join(id);
        ensure!(directory(&dir)?, "legacy snapshot {id} does not exist");
        Ok(Target {
            database: dir.join("pdm.db"),
            snapshot: None,
            objects: Objects::at(&dir),
            verification: None,
        })
    }

    fn prune(&self, retain: usize, newest: &str) -> Result<()> {
        let snapshots = snapshot_dirs(&self.root)?;
        if snapshots.len() <= retain {
            return Ok(());
        }
        let dir = self.root.join("snapshots");
        let mount = fs::Mount::at(&self.root)?;
        mount.check(&dir)?;
        for (_, id) in &snapshots {
            let path = dir.join(id);
            let metadata = read_snapshot(&path, id)?;
            mount.check(&path)?;
            check_database(&path.join("pdm.db"))?;
            ensure!(
                required(&path.join("pdm.db"))?.len() == metadata.database_bytes,
                "invalid database size for {id}"
            );
        }
        let mut len = snapshots.len();
        for (_, id) in snapshots {
            if len <= retain {
                break;
            }
            if id == newest {
                continue;
            }
            let retired = dir.join(format!(".retired-{}", Uuid::new_v4().simple()));
            disk::rename(dir.join(&id), &retired)?;
            sync_dir(&dir)?;
            discard_snapshot_files(&retired)?;
            tracing::info!(%id, "rotated expired backup snapshot");
            len -= 1;
        }
        Ok(())
    }
}

impl Target {
    fn refs(&self, path: &Path, integrity_check: bool) -> Result<References> {
        check_database(path)?;
        if let Some(snapshot) = &self.snapshot {
            ensure!(
                required(path)?.len() == snapshot.database_bytes
                    && file_hash(path)? == snapshot.database_hash,
                "snapshot database digest or size mismatch"
            );
        }
        let db = readonly(path)?;
        if integrity_check {
            verify_sqlite(&db, true)?;
        }
        let refs = References::read(&db)?;
        if let Some(s) = &self.snapshot {
            let (chunks, manifests) = object_counts(s)?;
            refs.ensure_counts(chunks, manifests)?;
        }
        Ok(refs)
    }

    fn check(&self, restore: Option<&Path>) -> Result<()> {
        check_database(&self.database)?;
        let mut database = self.database.clone();
        if let Some(dest) = restore {
            database = dest.join("pdm.db");
            fs::atomic(&database, |f| {
                std::io::copy(&mut File::open(&self.database)?, f)?;
                Ok(())
            })?;
        }
        let refs = self.refs(&database, true)?;
        let dest = restore.map(Objects::at);
        if let Some(dest) = &dest {
            create_dir(dest.root(Kind::Chunk))?;
            create_dir(dest.root(Kind::Manifest))?;
        }
        for hash in refs.manifests.keys() {
            let bytes = self.objects.manifest(hash, &refs)?;
            if let Some(dest) = &dest {
                dest.write_manifest(hash, &bytes)?;
            }
        }
        for (hash, chunk) in &refs.chunks {
            let path = self.objects.path(Kind::Chunk, hash)?;
            match &dest {
                Some(dest) => dest.write_chunk(hash, &path, chunk)?,
                None => verify_chunk(&path, hash, chunk, std::io::sink())?,
            }
        }
        Ok(())
    }
}

fn discard_snapshot_files(path: &Path) -> Result<()> {
    if !directory(path)? {
        return Ok(());
    }
    let parent = path.parent().context("staging path has no parent")?;
    fs::Mount::at(parent)?.check(path)?;
    for entry in disk::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().into_string().unwrap_or_default();
        if matches!(
            name.as_str(),
            "pdm.db"
                | "pdm.db-journal"
                | "pdm.db-wal"
                | "pdm.db-shm"
                | "snapshot.json"
                | "COMPLETE"
                | "verification.json"
        ) || fs::temporary_name(&name)
        {
            required(&entry.path())?;
            disk::remove_file(entry.path())?;
        }
    }
    disk::remove_dir(path)?;
    sync_dir(parent)
}

fn cleanup_staging(snapshots: &Path) -> Result<()> {
    for entry in disk::read_dir(snapshots)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| {
            name.strip_prefix(".pending-")
                .or_else(|| name.strip_prefix(".retired-"))
                .is_some_and(is_uuid)
        }) {
            if let Err(error) = discard_snapshot_files(&entry.path()) {
                tracing::warn!(%error, path = %entry.path().display(), "backup staging directory requires attention");
            }
        }
    }
    Ok(())
}
