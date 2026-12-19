use super::*;
use crate::blobs::{BlobStore, LocalBlobStore, ManifestStore};
use crate::db::{AcquireOutcome, Db};
use pdm_core::manifest::{ChunkEntry, ChunkerInfo, Manifest};
use rusqlite::params;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(crate) struct Fixture {
    pub tmp: tempfile::TempDir,
    pub cfg: ServerConfig,
    pub db: Db,
    pub repo: Repository,
}

impl Fixture {
    pub fn new(retain: usize) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = crate::config::parse("").unwrap();
        cfg.data_dir = tmp.path().join("live");
        // Exercise explicitly configured locations outside data_dir.
        cfg.sqlite_path = Some(tmp.path().join("sqlite/pdm.db"));
        cfg.local_blobs_dir = Some(tmp.path().join("objects"));
        cfg.backup_destination_dir = Some(tmp.path().join("backup"));
        cfg.retain_snapshots = retain;
        let db = Db::open(&cfg.resolved_sqlite_path()).unwrap();
        db.create_user("u", "admin", "test-token", "admin", None)
            .unwrap();
        db.create_vault("v", "Engineering").unwrap();
        let repo = Repository::from_config(&cfg).unwrap();
        Self { tmp, cfg, db, repo }
    }

    pub fn object(&self, raw: &[u8], compress: bool) -> String {
        let hash = blake3_hex(raw);
        let (bytes, codec) = if compress {
            (zstd::encode_all(raw, 3).unwrap(), "zstd")
        } else {
            (raw.to_vec(), "none")
        };
        LocalBlobStore::new(self.cfg.resolved_blobs_dir())
            .put(&hash, &bytes)
            .unwrap();
        self.db
            .put_chunk(&hash, raw.len() as i64, bytes.len() as i64, codec, &hash)
            .unwrap();
        hash
    }

    pub fn revision(
        &self,
        vault: &str,
        path: &str,
        chunks: &[&[u8]],
        compress: bool,
    ) -> (String, Vec<String>) {
        let mut offset = 0;
        let entries: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                let len = chunk.len() as u64;
                let entry = ChunkEntry {
                    hash: self.object(chunk, compress),
                    len,
                    offset,
                };
                offset += len;
                entry
            })
            .collect();
        let hashes: Vec<_> = entries.iter().map(|chunk| chunk.hash.clone()).collect();
        let raw = chunks.concat();
        let m = Manifest {
            schema_version: 1,
            vault_id: vault.into(),
            rel_path: path.into(),
            version: 0,
            parent_manifest_hash: String::new(),
            file_hash: blake3_hex(&raw),
            file_size: raw.len() as u64,
            chunker: ChunkerInfo {
                algorithm: "fastcdc-v2020".into(),
                min_bytes: 64,
                avg_bytes: 256,
                max_bytes: 1024,
            },
            chunks: entries,
            author: "u".into(),
            device_id: "d".into(),
            timestamp_unix: now(),
            comment: "test revision".into(),
        };
        let bytes = m.canonical_json().unwrap();
        let hash = blake3_hex(&bytes);
        ManifestStore::new(self.cfg.manifests_dir())
            .put(&hash, &bytes)
            .unwrap();
        self.db
            .commit_version_with_chunks(
                vault,
                path,
                &hash,
                m.file_size as i64,
                &m.file_hash,
                "u",
                "d",
                &m.comment,
                "{}",
                &hashes,
            )
            .unwrap();
        (hash, hashes)
    }

    fn root(&self) -> PathBuf {
        self.cfg
            .backup_destination_dir
            .as_ref()
            .unwrap()
            .join(REPOSITORY_DIR)
    }

    fn snapshot_dir(&self, s: &Snapshot) -> PathBuf {
        self.root().join("snapshots").join(&s.id)
    }

    fn stored(&self, hash: &str) -> PathBuf {
        Objects::at(&self.root()).path(Kind::Chunk, hash).unwrap()
    }
}

#[test]
fn backs_up_uncheckpointed_wal_and_preserves_every_revision_and_vault() {
    let t = Fixture::new(4);
    let wal = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    wal.execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let (old, chunk_ids) = t.revision("v", "drawing.cad", &[b"common", b"first"], true);
    let first = t.repo.create().unwrap();
    assert_eq!(first.new_chunks, 2);
    assert_eq!(first.new_manifests, 1);
    assert_eq!(first.reused_bytes, 0);
    assert!(first.database_bytes > 0);
    assert!(
        disk::metadata(sqlite_sidecar(&t.cfg.resolved_sqlite_path(), "-wal"))
            .unwrap()
            .len()
            > 0
    );

    // A checkpoint-free direct copy would not contain the committed row.
    let direct = t.tmp.path().join("raw-db");
    disk::copy(t.cfg.resolved_sqlite_path(), &direct).unwrap();
    let direct = readonly(&direct).unwrap();
    let direct_count: u64 = direct
        .query_row("SELECT COUNT(*) FROM file_versions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(direct_count, 0);
    t.repo.verify(&first.id).unwrap();

    t.db.create_vault("v2", "Assembly").unwrap();
    t.db.create_user("member", "member", "member-token", "member", None)
        .unwrap();
    let permissions = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    permissions
        .execute(
            "INSERT INTO vault_memberships VALUES ('v2','member','viewer',0)",
            [],
        )
        .unwrap();
    t.revision("v", "drawing.cad", &[b"common", b"edited"], true);
    t.revision("v2", "drawing.cad", &[b"common"], true);
    let locked =
        t.db.acquire_lock("v", "drawing.cad", "u", "admin", "d", 600)
            .unwrap();
    assert!(matches!(locked, AcquireOutcome::Granted(_)));
    // Deleted files retain versions and can still be downloaded by revision.
    t.db.mark_deleted("v", "drawing.cad").unwrap();
    let second = t.repo.create().unwrap();
    assert_eq!(second.new_chunks, 1);
    assert_eq!(second.existing_chunks, 2);
    assert_eq!(second.new_manifests, 2);
    assert_eq!(second.existing_manifests, 1);
    assert!(second.reused_bytes > 0);

    let snap = readonly(&t.snapshot_dir(&first).join("pdm.db")).unwrap();
    assert_eq!(
        snap.query_row("SELECT COUNT(*) FROM file_versions", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
    drop(snap);
    // The backup is independently restorable after loss of the live CAS.
    disk::remove_dir_all(t.cfg.resolved_blobs_dir()).unwrap();
    disk::remove_dir_all(t.cfg.manifests_dir()).unwrap();
    let restore = t.tmp.path().join("restored");
    t.repo.restore(&second.id, &restore).unwrap();
    assert!(t.repo.restore(&second.id, &restore).is_err());
    assert!(t
        .repo
        .restore(&second.id, &t.cfg.data_dir.join("other"))
        .is_err());
    assert!(t.repo.restore(&second.id, &t.root().join("other")).is_err());

    let restored = Db::open(&restore.join("pdm.db")).unwrap();
    assert_eq!(restored.user_count().unwrap(), 2);
    assert_eq!(restored.list_vaults().unwrap().len(), 2);
    assert!(restored.vault_access("member", "v2").unwrap().is_some());
    assert_eq!(restored.get_locks("v", None).unwrap().len(), 1);
    assert!(
        restored
            .get_file("v", "drawing.cad")
            .unwrap()
            .unwrap()
            .is_deleted
    );
    assert_eq!(restored.file_versions("v", "drawing.cad").unwrap().len(), 2);
    assert_eq!(
        restored
            .get_version("v", "drawing.cad", 1)
            .unwrap()
            .unwrap()
            .manifest_hash,
        old
    );
    let m = ManifestStore::new(restore.join("manifests"))
        .get(&old)
        .unwrap();
    let m: Manifest = serde_json::from_slice(&m).unwrap();
    assert_eq!(m.chunks[1].hash, chunk_ids[1]);
    let blobs = LocalBlobStore::new(restore.join("blobs"));
    let content: Vec<u8> = m
        .chunks
        .iter()
        .flat_map(|chunk| zstd::decode_all(blobs.get(&chunk.hash).unwrap().as_slice()).unwrap())
        .collect();
    assert_eq!(content, b"commonfirst");
}

#[test]
fn retains_168_unchanged_snapshots_with_one_copy_of_immutable_content() {
    let t = Fixture::new(168);
    let data: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
    let chunks = data.chunks(64 * 1024).collect::<Vec<_>>();
    let (_manifest, ids) = t.revision("v", "part", &chunks, false);
    let first = t.repo.create().unwrap();
    assert_eq!(first.new_chunks, chunks.len() as u64);
    let mut previous = first.id.clone();
    for _ in 1..168 {
        let next = t.repo.create().unwrap();
        assert!(next.id > previous);
        assert_eq!(next.copied_bytes, 0);
        assert_eq!(next.reused_bytes, first.copied_bytes);
        assert_eq!(next.existing_chunks, chunks.len() as u64);
        assert_eq!(next.existing_manifests, 1);
        previous = next.id;
    }
    assert_eq!(t.repo.list().unwrap().len(), 168);
    let mut objects = Vec::new();
    Objects::at(&t.root())
        .inventory(Kind::Chunk, |hash, _, bytes| {
            objects.push((hash.unwrap().to_owned(), bytes.len()));
            Ok(())
        })
        .unwrap();
    assert_eq!(objects.len(), chunks.len());
    assert_eq!(
        objects.iter().map(|(_, size)| size).sum::<u64>(),
        data.len() as u64
    );
    let keys: std::collections::HashSet<_> = objects.into_iter().map(|(key, _)| key).collect();
    assert_eq!(keys, ids.iter().cloned().collect());
    let mut manifest_sizes = Vec::new();
    Objects::at(&t.root())
        .inventory(Kind::Manifest, |_, _, bytes| {
            manifest_sizes.push(bytes.len());
            Ok(())
        })
        .unwrap();
    assert_eq!(manifest_sizes, vec![first.copied_bytes - data.len() as u64]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let live = Objects::new(t.cfg.resolved_blobs_dir(), t.cfg.manifests_dir())
            .path(Kind::Chunk, &ids[0])
            .unwrap();
        assert_ne!(
            disk::metadata(live).unwrap().ino(),
            disk::metadata(t.stored(&ids[0])).unwrap().ino()
        );
    }
    let newest = t.repo.create().unwrap();
    let listed = t.repo.list().unwrap();
    assert_eq!(listed.len(), 168);
    assert_eq!(listed[0].id, newest.id);
    assert!(!t.snapshot_dir(&first).exists());
    t.repo.verify(&listed.last().unwrap().id).unwrap();
    t.repo.verify(&newest.id).unwrap();
}

#[test]
fn snapshot_is_consistent_while_clients_commit_revisions() {
    let t = Fixture::new(4);
    let db = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    db.execute_batch(
        "CREATE TABLE test_padding(data); INSERT INTO test_padding VALUES (zeroblob(8000000));",
    )
    .unwrap();
    let stop = AtomicBool::new(false);
    let count = AtomicUsize::new(0);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for i in 0..500u32 {
                t.revision("v", "moving.cad", &[&i.to_le_bytes()], false);
                count.fetch_add(1, Ordering::Relaxed);
                if i == 0 {
                    ready_tx.send(()).unwrap();
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        ready_rx.recv().unwrap();
        let snapshot = t.repo.create();
        stop.store(true, Ordering::Relaxed);
        let snapshot = snapshot.unwrap();
        assert!(count.load(Ordering::Relaxed) > 1);
        t.repo.verify(&snapshot.id).unwrap();
        let db = readonly(&t.snapshot_dir(&snapshot).join("pdm.db")).unwrap();
        let captured: usize = db
            .query_row("SELECT COUNT(*) FROM file_versions", [], |r| r.get(0))
            .unwrap();
        assert!(captured >= 1 && captured <= count.load(Ordering::Relaxed));
    });
}

#[test]
fn gc_observes_grace_and_keeps_objects_referenced_by_any_snapshot() {
    let mut t = Fixture::new(3);
    let only_old = t.object(b"registered but never committed", false);
    let (_, common) = t.revision("v", "drawing", &[b"retained"], false);
    let first = t.repo.create().unwrap();
    let live = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    live.execute("DELETE FROM chunks WHERE chunk_hash=?1", [&only_old])
        .unwrap();
    let second = t.repo.create().unwrap();
    let initial = t.repo.gc(false).unwrap();
    assert_eq!(initial.unreferenced_objects, 0);
    t.repo.verify(&first.id).unwrap();
    assert!(t.stored(&only_old).is_file());

    t.repo.retain = 1;
    let third = t.repo.create().unwrap();
    assert!(!t.snapshot_dir(&first).exists() && !t.snapshot_dir(&second).exists());
    let dry = t.repo.gc(true).unwrap();
    assert_eq!(dry.grace_objects, 1);
    assert_eq!(dry.removed_objects, 0);
    assert!(!t.root().join("gc-grace.json").exists());
    assert_eq!(t.repo.gc(false).unwrap().grace_objects, 1);
    // Move time for the previously observed orphan forward without waiting.
    let records = HashMap::from([(format!("chunk:{only_old}"), now() - t.repo.grace_secs - 1)]);
    write_json(&t.root().join("gc-grace.json"), &records).unwrap();
    // Retired manifests are likewise collected, after their own grace.
    let orphan_manifest = blake3_hex(b"unreferenced manifest");
    Objects::at(&t.root())
        .write_manifest(&orphan_manifest, b"unreferenced manifest")
        .unwrap();
    let mut records = records;
    records.insert(
        format!("manifest:{orphan_manifest}"),
        now() - t.repo.grace_secs - 1,
    );
    write_json(&t.root().join("gc-grace.json"), &records).unwrap();
    let unrelated = t.root().join("blobs").join("keep.txt");
    disk::write(&unrelated, "unrelated").unwrap();
    assert_eq!(t.repo.gc(true).unwrap().eligible_objects, 2);
    assert!(t.stored(&only_old).exists());
    assert_eq!(t.repo.gc(false).unwrap().removed_objects, 2);
    assert!(!t.stored(&only_old).exists());
    assert!(t.stored(&common[0]).exists() && unrelated.exists());
    let live_objects = LocalBlobStore::new(t.cfg.resolved_blobs_dir());
    assert!(live_objects.exists(&only_old));
    t.repo.verify(&third.id).unwrap();
}

#[test]
fn reusing_a_previous_orphan_restarts_its_grace() {
    let t = Fixture::new(1);
    let hash = t.object(b"reappears", false);
    t.repo.create().unwrap();
    let live = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    let delete = || {
        live.execute("DELETE FROM chunks WHERE chunk_hash=?1", [&hash])
            .unwrap()
    };
    delete();
    t.repo.create().unwrap();
    let records = HashMap::from([(format!("chunk:{hash}"), now() - t.repo.grace_secs - 1)]);
    write_json(&t.root().join("gc-grace.json"), &records).unwrap();
    let reintroduced = t.object(b"reappears", false);
    assert_eq!(hash, reintroduced);
    assert_eq!(t.repo.create().unwrap().existing_chunks, 1);
    delete();
    t.repo.create().unwrap();
    assert_eq!(t.repo.gc(false).unwrap().grace_objects, 1);
    assert!(t.stored(&hash).exists());
}

#[test]
fn incomplete_or_corrupt_metadata_blocks_destructive_gc() {
    let t = Fixture::new(2);
    let (_, ids) = t.revision("v", "x", &[b"data"], false);
    let snapshot = t.repo.create().unwrap();
    let marker = t.snapshot_dir(&snapshot).join("COMPLETE");
    let bytes = disk::read(&marker).unwrap();
    disk::remove_file(&marker).unwrap();
    assert!(t.repo.gc(false).is_err());
    assert!(t.repo.verify(&snapshot.id).is_err());
    let row = t.repo.list().unwrap().pop().unwrap();
    assert!(row.snapshot.is_none() && row.error.is_some());
    disk::write(marker, bytes).unwrap();
    let db = t.snapshot_dir(&snapshot).join("pdm.db");
    let mut bytes = disk::read(&db).unwrap();
    let last = bytes.last_mut().unwrap();
    *last ^= 1;
    disk::write(&db, bytes).unwrap();
    assert!(t.repo.gc(false).is_err());
    assert!(t.stored(&ids[0]).exists());
}

#[test]
fn failed_or_interrupted_creates_preserve_prior_snapshots() {
    let t = Fixture::new(1);
    t.revision("v", "x", &[b"first"], false);
    let first = t.repo.create().unwrap();
    let stage = t
        .root()
        .join("snapshots")
        .join(format!(".pending-{}", Uuid::new_v4().simple()));
    disk::create_dir(&stage).unwrap();
    disk::write(stage.join("pdm.db"), b"incomplete").unwrap();
    assert_eq!(t.repo.list().unwrap().len(), 1);
    let (_, ids) = t.revision("v", "x", &[b"next"], false);
    let primary = Objects::new(t.cfg.resolved_blobs_dir(), t.cfg.manifests_dir())
        .path(Kind::Chunk, &ids[0])
        .unwrap();
    disk::remove_file(&primary).unwrap();
    assert!(t.repo.create().is_err());
    let restarted = Repository::from_config(&t.cfg).unwrap();
    assert!(restarted.last_create_error().unwrap().is_some());
    assert!(!stage.exists());
    assert_eq!(t.repo.list().unwrap()[0].id, first.id);
    t.repo.verify(&first.id).unwrap();
    disk::write(primary, b"next").unwrap();
    let recovered = restarted.create().unwrap();
    assert!(t.repo.last_create_error().unwrap().is_none());
    t.repo.verify(&recovered.id).unwrap();
}

#[test]
fn rejects_missing_or_corrupted_chunks_and_manifests() {
    let t = Fixture::new(1);
    let (manifest, ids) = t.revision("v", "x", &[b"data"], false);
    let snapshot = t.repo.create().unwrap();
    let blob = t.stored(&ids[0]);
    let restore = t.tmp.path().join("restore");
    disk::write(&blob, b"xata").unwrap(); // same length, so verify must hash
    assert!(t.repo.verify(&snapshot.id).is_err());
    assert!(t.repo.restore(&snapshot.id, &restore).is_err());
    assert!(!restore.exists());
    assert!(t.repo.list().unwrap()[0]
        .verification
        .as_ref()
        .unwrap()
        .error
        .is_some());
    disk::remove_file(&blob).unwrap();
    assert!(t.repo.verify(&snapshot.id).is_err());
    disk::write(&blob, b"data").unwrap();
    let manifest = t.root().join("manifests").join(format!("{manifest}.json"));
    let bytes = disk::read(&manifest).unwrap();
    disk::write(&manifest, b"{}").unwrap();
    assert!(t.repo.create().is_err());
    assert!(t.repo.verify(&snapshot.id).is_err());
    disk::remove_file(&manifest).unwrap();
    assert!(t.repo.verify(&snapshot.id).is_err());
    disk::write(manifest, bytes).unwrap();
    assert!(t.repo.verify(&snapshot.id).unwrap().error.is_none());
}

#[test]
fn recognizes_verifies_and_restores_legacy_snapshots_without_pruning_them() {
    let t = Fixture::new(1);
    let (manifest, ids) = t.revision("v", "legacy.cad", &[b"legacy"], true);
    let legacy = t
        .cfg
        .backup_destination_dir
        .as_ref()
        .unwrap()
        .join("snapshot-1700000000-1");
    disk::create_dir_all(&legacy).unwrap();
    online_backup(&t.cfg.resolved_sqlite_path(), &legacy.join("pdm.db")).unwrap();
    let blobs = LocalBlobStore::new(t.cfg.resolved_blobs_dir());
    LocalBlobStore::new(legacy.join("blobs"))
        .put(&ids[0], &blobs.get(&ids[0]).unwrap())
        .unwrap();
    let manifests = ManifestStore::new(t.cfg.manifests_dir());
    ManifestStore::new(legacy.join("manifests"))
        .put(&manifest, &manifests.get(&manifest).unwrap())
        .unwrap();
    let id = "snapshot-1700000000-1";
    assert!(t.repo.list().unwrap()[0].snapshot.is_none());
    assert!(t.repo.verify(id).unwrap().error.is_none());
    assert!(t.repo.list().unwrap()[0].verification.is_some());
    let dest = t.tmp.path().join("legacy-restore");
    t.repo.restore(id, &dest).unwrap();
    let db = Db::open(&dest.join("pdm.db")).unwrap();
    assert_eq!(
        db.get_version("v", "legacy.cad", 1)
            .unwrap()
            .unwrap()
            .manifest_hash,
        manifest
    );
    t.repo.create().unwrap();
    t.repo.create().unwrap();
    t.repo.gc(false).unwrap();
    assert_eq!(t.repo.list().unwrap().len(), 2);
    assert!(legacy.join("pdm.db").exists());
}

#[test]
fn repository_lock_prevents_concurrent_create_restore_verify_and_gc() {
    let t = Fixture::new(3);
    let snapshot = t.repo.create().unwrap();
    let guard = t.repo.lock(false).unwrap().unwrap();
    let from_another_process = Repository::from_config(&t.cfg).unwrap();
    assert!(from_another_process.create().unwrap_err().is::<Busy>());
    assert!(t.repo.gc(false).unwrap_err().is::<Busy>());
    assert!(t.repo.verify(&snapshot.id).unwrap_err().is::<Busy>());
    assert!(t
        .repo
        .restore(&snapshot.id, &t.tmp.path().join("restore"))
        .unwrap_err()
        .is::<Busy>());
    drop(guard);
    t.repo.verify(&snapshot.id).unwrap();
}

#[test]
fn refuses_invalid_paths_and_primary_overlap() {
    let t = Fixture::new(1);
    let mut config = t.cfg.clone();
    config.backup_destination_dir = Some(t.cfg.resolved_blobs_dir().join("backup"));
    assert!(Repository::from_config(&config).unwrap().create().is_err());
    t.repo.create().unwrap();
    assert!(t.repo.verify("../snapshot-0").is_err());
    assert!(t
        .repo
        .restore(r"..\snapshot-0", &t.tmp.path().join("restore"))
        .is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let actual = t.root().join("blobs");
        symlink(t.cfg.resolved_blobs_dir(), &actual).unwrap();
        assert!(t.repo.gc(false).is_err());
    }
}

#[test]
fn snapshot_creation_rejects_database_rows_with_unavailable_objects() {
    let t = Fixture::new(1);
    let conn = Connection::open(t.cfg.resolved_sqlite_path()).unwrap();
    conn.execute(
        "INSERT INTO chunks VALUES (?1, 1, 1, 'none', ?1, 0)",
        params![blake3_hex(b"x")],
    )
    .unwrap();
    assert!(t.repo.create().is_err());
    assert!(t.repo.list().unwrap().is_empty());
}

#[test]
fn storage_exhaustion_during_atomic_write_leaves_previous_file_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let published = tmp.path().join("published");
    disk::write(&published, "original").unwrap();
    let result = fs::atomic(&published, |file| {
        use std::io::Write;
        file.write_all(b"partial")?;
        Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into())
    });
    assert!(result.is_err());
    assert_eq!(disk::read(published).unwrap(), b"original");
    assert_eq!(disk::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn resumes_garbage_collection_after_partial_removal_and_cleans_abandoned_writes() {
    use std::fs::FileTimes;
    let t = Fixture::new(1);
    t.repo.create().unwrap();
    let previous = blake3_hex(b"already removed");
    let records = HashMap::from([(format!("chunk:{previous}"), now() - t.repo.grace_secs - 1)]);
    write_json(&t.root().join("gc-grace.json"), &records).unwrap();
    let objects = t.root().join("manifests");
    disk::create_dir(&objects).unwrap();
    let interrupted = objects.join(".pdm-write-ABC123");
    let file = File::create(&interrupted).unwrap();
    file.set_times(FileTimes::new().set_modified(UNIX_EPOCH))
        .unwrap();
    drop(file);
    let report = t.repo.gc(false).unwrap();
    assert_eq!(report.removed_objects, 1);
    assert!(!interrupted.exists());
    let after: HashMap<String, i64> =
        serde_json::from_slice(&disk::read(t.root().join("gc-grace.json")).unwrap()).unwrap();
    assert!(after.is_empty());
}
