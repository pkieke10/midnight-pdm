//! Direct tests for the SQLite metadata layer (`pdm_server::db::Db`).

use pdm_server::db::{AcquireOutcome, Db};

fn open_db() -> (tempfile::TempDir, Db) {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(&tmp.path().join("pdm.db")).unwrap();
    (tmp, db)
}

fn seed(db: &Db) {
    db.create_user("u-admin", "admin", "hash-admin", "admin", None)
        .unwrap();
    db.create_user("u-bob", "bob", "hash-bob", "member", None)
        .unwrap();
    db.create_vault("v-1", "main").unwrap();
}

#[test]
fn open_creates_schema_and_parent_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested/dir/pdm.db");
    let db = Db::open(&path).unwrap();
    assert!(path.exists());
    assert_eq!(db.user_count().unwrap(), 0);
    assert!(db.list_vaults().unwrap().is_empty());
    assert_eq!(db.latest_seq("missing").unwrap(), 0);
}

#[test]
fn users_lookup_and_passwords() {
    let (_tmp, db) = open_db();
    seed(&db);
    assert_eq!(db.user_count().unwrap(), 2);
    let users = db.list_users().unwrap();
    assert_eq!(
        users
            .iter()
            .map(|u| u.username.as_str())
            .collect::<Vec<_>>(),
        vec!["admin", "bob"]
    );

    let admin = db.user_by_name("admin").unwrap().unwrap();
    assert_eq!(admin.id, "u-admin");
    assert_eq!(admin.role, "admin");
    assert!(db.user_by_name("nobody").unwrap().is_none());

    let by_token = db.user_by_token("hash-bob").unwrap().unwrap();
    assert_eq!(by_token.username, "bob");
    assert!(db.user_by_token("unknown").unwrap().is_none());

    assert_eq!(db.password_hash_for("admin").unwrap(), None);
    db.set_password_hash("bob", "argon2-hash").unwrap();
    assert_eq!(
        db.password_hash_for("bob").unwrap().as_deref(),
        Some("argon2-hash")
    );

    // Duplicate username/token id fails.
    assert!(db
        .create_user("u-dup", "bob", "hash-dup", "member", None)
        .is_err());
}

#[test]
fn sessions_resolve_and_expire() {
    let (_tmp, db) = open_db();
    seed(&db);
    db.create_session("session-1", "u-admin", 3600).unwrap();
    let user = db.user_by_session("session-1").unwrap().unwrap();
    assert_eq!(user.username, "admin");

    db.create_session("session-expired", "u-admin", -60)
        .unwrap();
    assert!(db.user_by_session("session-expired").unwrap().is_none());
    assert!(db.user_by_session("missing").unwrap().is_none());

    db.sweep_expired().unwrap();
    // Valid session survives the sweep.
    assert!(db.user_by_session("session-1").unwrap().is_some());
}

#[test]
fn vault_lookup_by_id_or_name() {
    let (_tmp, db) = open_db();
    seed(&db);
    let by_id = db.get_vault("v-1").unwrap().unwrap();
    assert_eq!(by_id.name, "main");
    let by_name = db.get_vault("main").unwrap().unwrap();
    assert_eq!(by_name.id, "v-1");
    assert!(db.get_vault("nope").unwrap().is_none());

    assert!(db.create_vault("v-2", "main").is_err());
    db.create_vault("v-2", "engineering").unwrap();
    let names: Vec<String> = db
        .list_vaults()
        .unwrap()
        .into_iter()
        .map(|v| v.name)
        .collect();
    assert_eq!(names, vec!["engineering", "main"]);
}

#[test]
fn commit_version_bumps_versions_and_logs_parent() {
    let (_tmp, db) = open_db();
    seed(&db);

    let v1 = db
        .commit_version(
            "v-1",
            "Parts/a.sldprt",
            "m1",
            10,
            "f1",
            "u-admin",
            "dev",
            "first",
            "{}",
        )
        .unwrap();
    assert_eq!(v1, 1);
    let v2 = db
        .commit_version(
            "v-1",
            "Parts/a.sldprt",
            "m2",
            12,
            "f2",
            "u-bob",
            "dev2",
            "second",
            "{}",
        )
        .unwrap();
    assert_eq!(v2, 2);

    let file = db.get_file("v-1", "Parts/a.sldprt").unwrap().unwrap();
    assert_eq!(file.latest_version, 2);
    assert_eq!(file.latest_manifest.as_deref(), Some("m2"));
    assert!(!file.is_deleted);
    assert!(db.get_file("v-1", "missing").unwrap().is_none());

    // Version rows are newest-first.
    let versions = db.file_versions("v-1", "Parts/a.sldprt").unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version, 2);
    assert_eq!(versions[0].comment, "second");
    assert_eq!(versions[0].author_user_id, "u-bob");
    assert_eq!(versions[1].version, 1);
    let v1_row = db.get_version("v-1", "Parts/a.sldprt", 1).unwrap().unwrap();
    assert_eq!(v1_row.manifest_hash, "m1");
    assert!(db
        .get_version("v-1", "Parts/a.sldprt", 99)
        .unwrap()
        .is_none());

    let changes = db.changes_since("v-1", 0, 100).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].event_type, "UPSERT_VERSION");
    let payload: serde_json::Value = serde_json::from_str(&changes[1].payload_json).unwrap();
    assert_eq!(payload["version"], 2);
    assert_eq!(payload["parent_manifest_hash"], "m1");
    assert_eq!(db.latest_seq("v-1").unwrap(), changes[1].seq);

    // Only newer changes are returned, and limit applies.
    let after = db.changes_since("v-1", changes[0].seq, 100).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].seq, changes[1].seq);
    let limited = db.changes_since("v-1", 0, 1).unwrap();
    assert_eq!(limited.len(), 1);
}

#[test]
fn mark_deleted_hides_file_but_keeps_history() {
    let (_tmp, db) = open_db();
    seed(&db);
    db.commit_version("v-1", "b.txt", "m1", 1, "f1", "u-admin", "dev", "", "{}")
        .unwrap();
    db.mark_deleted("v-1", "b.txt").unwrap();

    assert!(db.list_files("v-1", false).unwrap().is_empty());
    let all = db.list_files("v-1", true).unwrap();
    assert_eq!(all.len(), 1);
    assert!(all[0].is_deleted);
    assert_eq!(db.file_versions("v-1", "b.txt").unwrap().len(), 1);
    let changes = db.changes_since("v-1", 0, 100).unwrap();
    assert_eq!(changes.last().unwrap().event_type, "DELETE");
}

#[test]
fn lock_lease_acquire_refresh_conflict_and_takeover() {
    let (_tmp, db) = open_db();
    seed(&db);

    let granted = match db
        .acquire_lock("v-1", "a.txt", "u-admin", "admin", "dev-a", 3600)
        .unwrap()
    {
        AcquireOutcome::Granted(l) => l,
        AcquireOutcome::Conflict(_) => panic!("expected grant"),
    };
    assert_eq!(granted.owner_username, "admin");
    assert_eq!(granted.owner_device_id, "dev-a");
    assert!(granted.expires_at > granted.acquired_at);

    // Same user refreshes; expiry extends and owner stays.
    let refreshed = match db
        .acquire_lock("v-1", "a.txt", "u-admin", "admin", "dev-a", 7200)
        .unwrap()
    {
        AcquireOutcome::Granted(l) => l,
        AcquireOutcome::Conflict(_) => panic!("expected refresh grant"),
    };
    assert!(refreshed.expires_at > granted.expires_at);

    // Different user gets a conflict pointing at the current owner.
    match db
        .acquire_lock("v-1", "a.txt", "u-bob", "bob", "dev-b", 3600)
        .unwrap()
    {
        AcquireOutcome::Conflict(l) => assert_eq!(l.owner_username, "admin"),
        AcquireOutcome::Granted(_) => panic!("expected conflict"),
    }

    // An expired lease can be taken over by another user.
    db.acquire_lock("v-1", "expired.txt", "u-admin", "admin", "dev-a", -60)
        .unwrap();
    match db
        .acquire_lock("v-1", "expired.txt", "u-bob", "bob", "dev-b", 3600)
        .unwrap()
    {
        AcquireOutcome::Granted(l) => assert_eq!(l.owner_username, "bob"),
        AcquireOutcome::Conflict(_) => panic!("expired lock should be free"),
    }

    let all = db.get_locks("v-1", None).unwrap();
    assert_eq!(all.len(), 2);
    let filtered = db.get_locks("v-1", Some(&["a.txt".to_string()])).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].rel_path, "a.txt");
}

#[test]
fn lock_release_heartbeat_force_and_sweep() {
    let (_tmp, db) = open_db();
    seed(&db);
    db.acquire_lock("v-1", "a.txt", "u-admin", "admin", "dev-a", 3600)
        .unwrap();
    db.acquire_lock("v-1", "b.txt", "u-bob", "bob", "dev-b", 3600)
        .unwrap();

    // Heartbeat only refreshes matching owner+device.
    assert_eq!(
        db.heartbeat("v-1", &["a.txt".into()], "u-admin", "wrong-device", 3600)
            .unwrap(),
        0
    );
    assert_eq!(
        db.heartbeat("v-1", &["a.txt".into()], "u-admin", "dev-a", 3600)
            .unwrap(),
        1
    );
    assert_eq!(
        db.heartbeat("v-1", &["missing".into()], "u-admin", "dev-a", 3600)
            .unwrap(),
        0
    );

    // Release only affects the owner's own lock.
    let released = db
        .release_locks("v-1", &["a.txt".into(), "b.txt".into()], "u-bob", "dev-b")
        .unwrap();
    assert_eq!(released, vec!["b.txt".to_string()]);
    assert_eq!(db.get_locks("v-1", None).unwrap().len(), 1);

    // Force release works for admin regardless of owner.
    assert!(db.force_release("v-1", "a.txt").unwrap());
    assert!(!db.force_release("v-1", "a.txt").unwrap());
    assert!(db.get_locks("v-1", None).unwrap().is_empty());

    // Sweep drops expired leases.
    db.acquire_lock("v-1", "old.txt", "u-admin", "admin", "dev-a", -10)
        .unwrap();
    db.acquire_lock("v-1", "live.txt", "u-admin", "admin", "dev-a", 3600)
        .unwrap();
    assert_eq!(db.sweep_expired().unwrap(), 1);
    let locks = db.get_locks("v-1", None).unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].rel_path, "live.txt");
}

#[test]
fn chunks_exist_missing_and_store() {
    let (_tmp, db) = open_db();
    assert!(db.missing_chunks(&[]).unwrap().is_empty());
    let hashes: Vec<String> = (0..600).map(|i| format!("{i:064x}")).collect();
    let missing = db.missing_chunks(&hashes).unwrap();
    assert_eq!(missing.len(), 600);

    db.put_chunk(&hashes[0], 10, 5, "zstd", &hashes[0]).unwrap();
    // Idempotent insert keeps the original row.
    db.put_chunk(&hashes[0], 99, 99, "none", "other").unwrap();
    assert!(db.chunk_exists(&hashes[0]).unwrap());
    let row = db.get_chunk(&hashes[0]).unwrap().unwrap();
    assert_eq!(row.raw_size, 10);
    assert_eq!(row.stored_size, 5);
    assert_eq!(row.codec, "zstd");
    assert_eq!(row.storage_key, hashes[0]);
    assert!(db.get_chunk(&hashes[1]).unwrap().is_none());

    let missing = db
        .missing_chunks(&[hashes[0].clone(), hashes[1].clone(), hashes[500].clone()])
        .unwrap();
    assert_eq!(missing, vec![hashes[1].clone(), hashes[500].clone()]);
}

#[test]
fn db_path_is_displayed_in_errors() {
    // Opening a directory as a database fails with a contextual message.
    let tmp = tempfile::tempdir().unwrap();
    let err = Db::open(tmp.path()).err().expect("open dir must fail");
    assert!(err.to_string().contains("opening sqlite"));
}
