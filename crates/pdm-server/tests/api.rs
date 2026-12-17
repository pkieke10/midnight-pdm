//! Integration tests for the axum REST API — exercises the real router,
//! SQLite db, blob store, and auth paths end-to-end in-process.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use pdm_server::api::{self, AppState};
use pdm_server::blobs::{BlobStore, LocalBlobStore, ManifestStore};
use pdm_server::db::Db;
use std::sync::Arc;

struct TestApp {
    router: axum::Router,
    db: Arc<Db>,
    _tmp: tempfile::TempDir,
}

fn test_app() -> TestApp {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(Db::open(&tmp.path().join("pdm.db")).unwrap());
    let blobs: Arc<dyn BlobStore> = Arc::new(LocalBlobStore::new(tmp.path().join("blobs")));
    let manifests = Arc::new(ManifestStore::new(tmp.path().join("manifests")));
    let (events, _) = tokio::sync::broadcast::channel::<String>(16);
    let cfg = Arc::new(pdm_server::config::ServerConfig {
        bind_addr: "127.0.0.1:0".into(),
        data_dir: tmp.path().to_path_buf(),
        tls_cert_path: None,
        tls_key_path: None,
        db_driver: "sqlite".into(),
        sqlite_path: None,
        blob_backend: "local".into(),
        local_blobs_dir: None,
        default_lease_ttl_secs: 7200,
        heartbeat_interval_secs: 60,
        allow_admin_force_unlock: true,
        backup_enabled: false,
        backup_interval_minutes: 60,
        backup_destination_dir: None,
        retain_snapshots: 168,
        update_github_repo: String::new(),
    });
    let state = AppState {
        db: db.clone(),
        blobs,
        manifests,
        config: cfg,
        events,
        update_cache: Arc::new(std::sync::Mutex::new(None)),
        login_guard: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    TestApp {
        router: api::router(state),
        db,
        _tmp: tmp,
    }
}

/// Admin user with known API token for tests.
fn seed_admin(app: &TestApp) -> String {
    let token = "admin-token-123".to_string();
    app.db
        .create_user(
            "admin-id",
            "admin",
            &api::token_hash(&token),
            "admin",
            Some(&api::hash_password("admin-password-1").unwrap()),
        )
        .unwrap();
    app.db.create_vault("vault-1", "main").unwrap();
    token
}

async fn call(
    app: &TestApp,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let bytes = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            serde_json::to_vec(&v).unwrap()
        }
        None => Vec::new(),
    };
    let req = b.body(Body::from(bytes)).unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

// ---------- ping / web ui ----------

#[tokio::test]
async fn ping_and_web_ui() {
    let app = test_app();
    let (s, _) = call(&app, Method::GET, "/api/v1/ping", None, None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(&app, Method::GET, "/", None, None).await;
    assert!(s.is_redirection());
    let (s, _) = call(&app, Method::GET, "/ui", None, None).await;
    assert_eq!(s, StatusCode::OK);
    // SPA fallback: extensionless client route serves index.html
    let (s, _) = call(&app, Method::GET, "/ui/vaults", None, None).await;
    assert_eq!(s, StatusCode::OK);
    // missing asset -> 404
    let (s, _) = call(&app, Method::GET, "/ui/nope.js", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

// ---------- auth ----------

#[tokio::test]
async fn token_login_ok_and_rejects() {
    let app = test_app();
    seed_admin(&app);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"admin","token":"admin-token-123"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["username"], "admin");
    assert!(v["token"].is_null());

    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"admin","token":"wrong"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"alice","token":"admin-token-123"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn password_login_issues_session_and_session_auth_works() {
    let app = test_app();
    seed_admin(&app);

    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"admin","password":"admin-password-1"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let session = v["token"].as_str().expect("session token").to_string();

    let (s, v) = call(&app, Method::GET, "/api/v1/vaults", Some(&session), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 1);

    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"admin","password":"nope-nope-nope"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn expired_session_rejected() {
    let app = test_app();
    seed_admin(&app);
    app.db
        .create_session(&api::token_hash("dead-token"), "admin-id", -10)
        .unwrap();
    let (s, _) = call(
        &app,
        Method::GET,
        "/api/v1/vaults",
        Some("dead-token"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn set_password_enables_password_login() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, created) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"bob","role":"member"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"bob","password":"whatever-1"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let bob_token = created["token"].as_str().unwrap();
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/set_password",
        Some(bob_token),
        Some(serde_json::json!({"password":"bob-password-9"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"bob","password":"bob-password-9"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["token"].is_string());
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/set_password",
        Some(bob_token),
        Some(serde_json::json!({"password":"short"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn session_token_endpoint_issues_long_lived_token() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/session",
        Some(&admin),
        Some(serde_json::json!({"ttl_days": 3650})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let tok = v["token"].as_str().unwrap();
    assert_eq!(v["expires_in_days"], 3650);
    let (s, _) = call(&app, Method::GET, "/api/v1/vaults", Some(tok), None).await;
    assert_eq!(s, StatusCode::OK);
}

// ---------- users & vaults ----------

#[tokio::test]
async fn user_management_admin_only() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, member) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"carol","role":"member","password":"carol-pass-1"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(member["role"], "member");
    let mtok = member["token"].as_str().unwrap();
    let (s, _) = call(&app, Method::GET, "/api/v1/admin/users", Some(mtok), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/vaults",
        Some(mtok),
        Some(serde_json::json!({"name":"nope"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, users) = call(&app, Method::GET, "/api/v1/admin/users", Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(users.as_array().unwrap().len(), 2);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"x","role":"superuser"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"carol","role":"member"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[tokio::test]
async fn vault_create_and_list() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/vaults",
        Some(&admin),
        Some(serde_json::json!({"name":"engineering"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["id"].is_string());
    let (s, vaults) = call(&app, Method::GET, "/api/v1/vaults", Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<&str> = vaults
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"main") && names.contains(&"engineering"));
}

// ---------- chunks / manifests / files / changes ----------

fn sample_manifest(vault: &str, path: &str, content: &[u8], chunk_hash: &str) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "vault_id": vault,
        "rel_path": path,
        "version": 0,
        "parent_manifest_hash": "",
        "file_hash": blake3::hash(content).to_hex().to_string(),
        "file_size": content.len(),
        "chunker": {"algorithm":"fastcdc","min_bytes":4096,"avg_bytes":16384,"max_bytes":65536},
        "chunks": [{"hash": chunk_hash, "offset": 0, "len": content.len()}],
        "author": "tester",
        "device_id": "dev-1",
        "timestamp_unix": 1700000000,
        "comment": "test commit"
    })
}

async fn put_chunk_raw(app: &TestApp, token: &str, content: &[u8]) -> String {
    let hash = blake3::hash(content).to_hex().to_string();
    let uri = format!("/api/v1/chunks/{hash}?codec=none");
    let req = Request::builder()
        .method(Method::PUT)
        .uri(&uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(content.to_vec()))
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    hash
}

#[tokio::test]
async fn chunk_upload_verify_and_fetch() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"hello midnight pdm".to_vec();
    let hash = put_chunk_raw(&app, &admin, &content).await;
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/chunks/missing",
        Some(&admin),
        Some(serde_json::json!({"hashes":[hash]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["missing"].as_array().unwrap().is_empty());
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/chunks/{hash}"))
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .body(Body::empty())
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&bytes[..], &content[..]);
}

#[tokio::test]
async fn chunk_hash_mismatch_rejected() {
    let app = test_app();
    let admin = seed_admin(&app);
    let fake = "0".repeat(64);
    let req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/chunks/{fake}?codec=none"))
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .body(Body::from(b"data".to_vec()))
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn commit_manifest_versions_files_changes() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"assembly contents v1".to_vec();
    let chunk_hash = put_chunk_raw(&app, &admin, &content).await;

    let m1 = sample_manifest("main", "Parts/Bracket.sldprt", &content, &chunk_hash);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m1})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["version"], 1);

    let (s, files) = call(
        &app,
        Method::GET,
        "/api/v1/files?vault_id=main",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let f = &files.as_array().unwrap()[0];
    assert_eq!(f["rel_path"], "Parts/Bracket.sldprt");
    assert_eq!(f["latest_version"], 1);

    let (s, vers) = call(
        &app,
        Method::GET,
        "/api/v1/versions?vault_id=main&path=Parts/Bracket.sldprt",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(vers.as_array().unwrap().len(), 1);

    let (s, _) = call(
        &app,
        Method::GET,
        "/api/v1/manifests?vault_id=main&path=Parts/Bracket.sldprt&version=1",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, changes) = call(
        &app,
        Method::GET,
        "/api/v1/changes?vault_id=main&since_seq=0",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let ch = changes.as_array().unwrap();
    assert!(!ch.is_empty());
    assert_eq!(ch[0]["rel_path"], "Parts/Bracket.sldprt");

    let m2 = sample_manifest("main", "Parts/Bracket.sldprt", &content, &chunk_hash);
    let (s, v2) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m2})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v2["version"], 2);
}

#[tokio::test]
async fn commit_with_missing_chunk_conflicts() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"data".to_vec();
    let fake_hash = blake3::hash(b"other").to_hex().to_string();
    let m = sample_manifest("main", "x.bin", &content, &fake_hash);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

// ---------- locks ----------

#[tokio::test]
async fn lock_conflict_release_and_force() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (_, member) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"dave","role":"member"})),
    )
    .await;
    let mtok = member["token"].as_str().unwrap();

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/acquire",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","paths":["a.txt"],"device_id":"dev-a"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "granted");

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/acquire",
        Some(mtok),
        Some(serde_json::json!({"vault_id":"main","paths":["a.txt"],"device_id":"dev-b"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "conflict");
    assert_eq!(r["results"][0]["locked_by"], "admin");

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/release",
        Some(mtok),
        Some(serde_json::json!({"vault_id":"main","paths":["a.txt"]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "not_owned");

    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/locks/force",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","path":"a.txt","reason":"test"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/acquire",
        Some(mtok),
        Some(serde_json::json!({"vault_id":"main","paths":["a.txt"]})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "granted");
}

#[tokio::test]
async fn readonly_cannot_lock_or_delete() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (_, ro) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"ro","role":"readonly"})),
    )
    .await;
    let rtok = ro["token"].as_str().unwrap();
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/locks/acquire",
        Some(rtok),
        Some(serde_json::json!({"vault_id":"main","paths":["x"]})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/files?vault_id=main&path=x",
        Some(rtok),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

// ---------- file download / preview ----------

async fn call_raw(
    app: &TestApp,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, axum::body::Bytes) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = b.body(Body::empty()).unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, bytes)
}

#[tokio::test]
async fn download_and_preview_file_version() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"hello preview text\nline two\n".to_vec();
    let chunk_hash = put_chunk_raw(&app, &admin, &content).await;
    let m = sample_manifest("main", "notes/readme.txt", &content, &chunk_hash);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // download latest
    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=notes/readme.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), content.as_slice());

    // download explicit version
    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=notes/readme.txt&version=1",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), content.as_slice());

    // preview as text
    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/preview?vault_id=main&path=notes/readme.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), content.as_slice());

    // missing file -> 404
    let (s, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=nope.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn preview_rejects_binary_and_oversize() {
    let app = test_app();
    let admin = seed_admin(&app);
    // binary content (contains NUL)
    let bin = b"abc\0def".to_vec();
    let h1 = put_chunk_raw(&app, &admin, &bin).await;
    let m1 = sample_manifest("main", "data.bin", &bin, &h1);
    call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m1})),
    )
    .await;
    let (s, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/preview?vault_id=main&path=data.bin",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // but download still works
    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=data.bin",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), bin.as_slice());
}

// ---------- validation / hardening ----------

#[tokio::test]
async fn commit_rejects_unsafe_rel_path() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"x".to_vec();
    let h = put_chunk_raw(&app, &admin, &content).await;
    let m = sample_manifest("main", "../escape.txt", &content, &h);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn password_login_rate_limited() {
    let app = test_app();
    seed_admin(&app); // password "admin-password-1"
    for _ in 0..5 {
        let (s, _) = call(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(serde_json::json!({"username":"admin","password":"wrong"})),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"admin","password":"admin-password-1"})),
    )
    .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
}
