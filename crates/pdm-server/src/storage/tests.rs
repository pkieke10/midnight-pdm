use super::*;
use crate::backup::tests::Fixture;
use crate::blobs::{BlobStore, LocalBlobStore};

#[test]
fn distinguishes_logical_physical_history_and_cross_vault_sharing() {
    let t = Fixture::new(4);
    t.db.create_vault("second", "Second").unwrap();
    let (common, old, new) = ([b'a'; 1024], [b'b'; 1024], [b'c'; 1024]);
    let (_, hashes) = t.revision("v", "a.cad", &[&common, &old], true);
    let (_, latest) = t.revision("v", "a.cad", &[&common, &new], true);
    t.revision("second", "b.cad", &[&common, &old], true);
    let first = t.repo.create().unwrap();
    let second = t.repo.create().unwrap();
    assert_eq!(second.copied_bytes, 0);
    let sample = collect(&t.cfg);
    let overview = sample.overview.unwrap();
    let blobs = LocalBlobStore::new(t.cfg.resolved_blobs_dir());
    let a = blobs.get(&hashes[0]).unwrap().len() as u64;
    let b = blobs.get(&hashes[1]).unwrap().len() as u64;
    let c = blobs.get(&latest[1]).unwrap().len() as u64;
    assert_eq!(overview.unique_chunks, 3);
    assert_eq!(overview.physical_chunk_bytes, a + b + c);
    assert_eq!(overview.current_logical_bytes, 4096);
    assert_eq!(overview.retained_revision_logical_bytes, 6144);
    assert_eq!(
        overview.compression_savings_bytes,
        3072 - i128::from(a + b + c)
    );
    assert_eq!(overview.deduplication_savings_bytes, 3072);
    assert_eq!(
        (
            overview.file_count,
            overview.revision_count,
            overview.vault_count
        ),
        (2, 3, 2)
    );
    assert_eq!(
        overview.primary_bytes,
        overview.physical_chunk_bytes + overview.manifest_bytes + overview.database_bytes
    );
    assert!(overview.database_bytes > file_len(&t.cfg.resolved_sqlite_path()).unwrap());
    assert_eq!(sample.vaults[0].referenced_chunk_bytes, a + b + c);
    assert_eq!(sample.vaults[0].history_chunk_bytes, b);
    assert_eq!(sample.vaults[0].revision_count, 2);
    assert_eq!(sample.vaults[1].referenced_chunk_bytes, a + b);
    assert_eq!(sample.vaults[1].history_chunk_bytes, 0);
    assert_eq!(sample.vaults[1].current_logical_bytes, 2048);
    assert!(sample.vaults[1].last_modified_at.is_some());
    assert_eq!(sample.backups.snapshots.len(), 2);
    assert_eq!(
        sample.backups.incremental_savings_bytes,
        Some(first.copied_bytes)
    );
    assert!(
        sample.backups.repository_bytes.unwrap()
            > first.database_bytes + second.database_bytes + first.copied_bytes
    );
    assert_eq!(overview.separate_backup_filesystem, Some(false));
}

#[test]
fn reconciles_orphans_missing_objects_size_mismatches_and_temporary_files() {
    let t = Fixture::new(2);
    let (manifest, hashes) = t.revision("v", "a.cad", &[b"registered", b"missing"], false);
    let root = t.cfg.resolved_blobs_dir();
    let store = LocalBlobStore::new(&root);
    let orphan = pdm_core::hash::blake3_hex(b"orphan");
    store.put(&orphan, b"orphan").unwrap();
    let path = |h: &str| root.join(&h[..2]).join(&h[2..4]).join(h);
    fs::remove_file(path(&hashes[1])).unwrap();
    fs::write(path(&hashes[0]), b"size mismatch").unwrap();
    fs::write(root.join(".tmp"), b"tmp").unwrap();
    fs::remove_file(t.cfg.manifests_dir().join(format!("{manifest}.json"))).unwrap();
    let overview = collect(&t.cfg).overview.unwrap();
    let r = overview.reconciliation;
    assert_eq!(r.orphan_chunks, 1);
    assert_eq!(r.orphan_chunk_bytes, 6);
    assert_eq!(r.missing_chunks, 1);
    assert_eq!(r.mismatched_chunks, 1);
    assert_eq!(r.missing_manifests, 1);
    assert_eq!(r.invalid_current_manifests, 1);
    assert_eq!(r.other_object_bytes, 3);
    assert_eq!(overview.unique_chunks, 2);
    assert_eq!(overview.physical_chunk_bytes, 19);
}

#[test]
fn capacity_thresholds_and_filesystem_identity_are_independent_of_byte_counts() {
    let make = |available, identity: &str| {
        Filesystem::from_capacity(
            "test".into(),
            platform::Capacity {
                total: 1000,
                available,
                identity: identity.into(),
            },
            80,
            90,
        )
    };
    assert_eq!(make(201, "1").level, Level::Normal);
    assert_eq!(make(200, "1").level, Level::Warning);
    assert_eq!(make(101, "1").level, Level::Warning);
    assert_eq!(make(100, "1").level, Level::Critical);
    let primary = [make(200, "1"), make(500, "2")];
    assert_eq!(
        separate_filesystem(&primary, Some(&make(200, "2"))),
        Some(false)
    );
    assert_eq!(
        separate_filesystem(&primary, Some(&make(200, "3"))),
        Some(true)
    );
    assert_eq!(separate_filesystem(&primary, None), None);
}

#[test]
fn reports_missing_and_unavailable_backup_destinations_without_losing_primary_stats() {
    let mut t = Fixture::new(2);
    let sample = collect(&t.cfg);
    assert!(sample.overview.is_ok());
    assert!(sample.backups.error.is_some());
    assert!(sample.backups.repository_bytes.is_none());
    fs::write(
        t.cfg.backup_destination_dir.as_ref().unwrap(),
        b"destination is a file",
    )
    .unwrap();
    let sample = collect(&t.cfg);
    assert!(sample.overview.is_ok() && sample.backups.error.is_some());
    assert!(sample.backups.filesystem.is_none());
    t.cfg.backup_destination_dir = None;
    let sample = collect(&t.cfg);
    assert!(sample.overview.is_ok() && sample.backups.error.is_none());
    assert!(sample.backups.snapshots.is_empty());
}
