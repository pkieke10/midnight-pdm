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
    test_app_at(tempfile::tempdir().unwrap())
}

fn test_app_at(tmp: tempfile::TempDir) -> TestApp {
    test_app_with_backups(tmp, None)
}

fn test_app_with_backups(
    tmp: tempfile::TempDir,
    backup_destination_dir: Option<std::path::PathBuf>,
) -> TestApp {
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
        backup_destination_dir,
        retain_snapshots: 168,
        backup_gc_grace_hours: 24,
        storage_warning_percent: 80,
        storage_critical_percent: 90,
        update_github_repo: String::new(),
    });
    let state = AppState {
        db: db.clone(),
        blobs,
        manifests,
        config: cfg.clone(),
        maintenance: pdm_server::maintenance::Maintenance::new(cfg),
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
    // Manifest commits are check-ins and now require the matching active
    // device lease. Set up that prerequisite for these in-process API calls.
    if method == Method::POST && uri == "/api/v1/manifests/commit" {
        if let (Some(token), Some(manifest)) =
            (token, body.as_ref().and_then(|body| body.get("manifest")))
        {
            if let (Some(vault), Some(path)) = (
                manifest.get("vault_id").and_then(serde_json::Value::as_str),
                manifest.get("rel_path").and_then(serde_json::Value::as_str),
            ) {
                if let Some(user) = app.db.user_by_token(&api::token_hash(token)).unwrap() {
                    let device = manifest
                        .get("device_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    let vault_id = app.db.get_vault(vault).unwrap().unwrap().id;
                    app.db
                        .acquire_lock(&vault_id, path, &user.id, &user.username, device, 3600)
                        .unwrap();
                }
            }
        }
    }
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
async fn manifest_check_in_requires_matching_active_device_lock() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"lock-gated check-in";
    let hash = put_chunk_raw(&app, &admin, content).await;
    let manifest = sample_manifest("main", "locked.txt", content, &hash);
    let request = || {
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/manifests/commit")
            .header(header::AUTHORIZATION, format!("Bearer {admin}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({"manifest": manifest}).to_string(),
            ))
            .unwrap()
    };
    let response = tower::ServiceExt::oneshot(app.router.clone(), request())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::LOCKED);

    let vault_id = app.db.get_vault("main").unwrap().unwrap().id;
    let user = app
        .db
        .user_by_token(&api::token_hash(&admin))
        .unwrap()
        .unwrap();
    app.db
        .acquire_lock(
            &vault_id,
            "locked.txt",
            &user.id,
            &user.username,
            "other-device",
            3600,
        )
        .unwrap();
    let response = tower::ServiceExt::oneshot(app.router.clone(), request())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::LOCKED);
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
    grant(
        &app,
        &admin,
        member["id"].as_str().unwrap(),
        "main",
        "editor",
        false,
    )
    .await;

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
    grant(
        &app,
        &admin,
        ro["id"].as_str().unwrap(),
        "main",
        "viewer",
        false,
    )
    .await;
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

// ---------- additional coverage: validation, zstd, limits, locks ----------

async fn put_chunk_with_codec(
    app: &TestApp,
    token: &str,
    hash: &str,
    codec: &str,
    body: &[u8],
) -> StatusCode {
    let req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/chunks/{hash}?codec={codec}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body.to_vec()))
        .unwrap();
    tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn chunk_upload_zstd_roundtrip_and_validation() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"compressible chunk data ".repeat(40);
    let hash = blake3::hash(&content).to_hex().to_string();
    let compressed = zstd::stream::encode_all(&content[..], 3).unwrap();

    assert_eq!(
        put_chunk_with_codec(&app, &admin, &hash, "zstd", &compressed).await,
        StatusCode::CREATED
    );
    let (s, body) = call_raw(
        &app,
        Method::GET,
        &format!("/api/v1/chunks/{hash}"),
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), compressed.as_slice());

    // Invalid inputs are rejected.
    assert_eq!(
        put_chunk_with_codec(&app, &admin, &hash, "bogus", &compressed).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_chunk_with_codec(&app, &admin, &hash, "none", &[]).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_chunk_with_codec(&app, &admin, "not-a-hash", "none", b"x").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_chunk_with_codec(&app, &admin, &"a".repeat(64), "none", b"x").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_chunk_with_codec(&app, &admin, &hash, "zstd", b"not zstd").await,
        StatusCode::BAD_REQUEST
    );
    let (s, _) = call_raw(&app, Method::GET, "/api/v1/chunks/not-a-hash", Some(&admin)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn manifest_validation_rejects_malformed_layouts() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"abc".to_vec();
    let hash = put_chunk_raw(&app, &admin, &content).await;

    // Bad file hash.
    let mut m = sample_manifest("main", "x.txt", &content, &hash);
    m["file_hash"] = serde_json::json!("not-a-hash");
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Chunk length does not add up to file_size.
    let mut m = sample_manifest("main", "x.txt", &content, &hash);
    m["chunks"][0]["len"] = serde_json::json!(2);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Invalid chunk hash.
    let mut m = sample_manifest("main", "x.txt", &content, &hash);
    m["chunks"][0]["hash"] = serde_json::json!("../escape");
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Unsupported schema.
    let mut m = sample_manifest("main", "x.txt", &content, &hash);
    m["schema_version"] = serde_json::json!(2);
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
async fn zstd_committed_file_previews_and_downloads() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"zstd stored preview text\n".repeat(10);
    let hash = blake3::hash(&content).to_hex().to_string();
    let compressed = zstd::stream::encode_all(&content[..], 3).unwrap();
    assert_eq!(
        put_chunk_with_codec(&app, &admin, &hash, "zstd", &compressed).await,
        StatusCode::CREATED
    );
    let m = sample_manifest("main", "docs/z.txt", &content, &hash);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/preview?vault_id=main&path=docs/z.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), content.as_slice());

    let (s, body) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=docs/z.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body.as_ref(), content.as_slice());
}

#[tokio::test]
async fn changes_respect_since_and_limit() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"change log data".to_vec();
    let h = put_chunk_raw(&app, &admin, &content).await;
    for _ in 0..3 {
        let m = sample_manifest("main", "log.txt", &content, &h);
        let (s, _) = call(
            &app,
            Method::POST,
            "/api/v1/manifests/commit",
            Some(&admin),
            Some(serde_json::json!({"manifest": m})),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, all) = call(
        &app,
        Method::GET,
        "/api/v1/changes?vault_id=main&since_seq=0",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let arr = all.as_array().unwrap();
    assert_eq!(arr.len(), 6);
    let first_seq = arr[0]["seq"].as_i64().unwrap();
    let last_seq = arr[5]["seq"].as_i64().unwrap();

    let (s, limited) = call(
        &app,
        Method::GET,
        "/api/v1/changes?vault_id=main&since_seq=0&limit=1",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(limited.as_array().unwrap().len(), 1);

    let (s, after) = call(
        &app,
        Method::GET,
        &format!("/api/v1/changes?vault_id=main&since_seq={first_seq}"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let after = after.as_array().unwrap();
    assert_eq!(after.len(), 5);
    assert_eq!(after.last().unwrap()["seq"].as_i64().unwrap(), last_seq);
}

#[tokio::test]
async fn delete_file_hides_from_default_listing() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"delete me".to_vec();
    let h = put_chunk_raw(&app, &admin, &content).await;
    let m = sample_manifest("main", "gone.txt", &content, &h);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/files?vault_id=main&path=gone.txt&device_id=dev-1",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let (s, files) = call(
        &app,
        Method::GET,
        "/api/v1/files?vault_id=main",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(files.as_array().unwrap().is_empty());

    let (s, files) = call(
        &app,
        Method::GET,
        "/api/v1/files?vault_id=main&include_deleted=true",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(files.as_array().unwrap().len(), 1);
    assert_eq!(files[0]["is_deleted"], true);

    // History is retained.
    let (s, versions) = call(
        &app,
        Method::GET,
        "/api/v1/versions?vault_id=main&path=gone.txt",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(versions.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn lock_heartbeat_list_and_readonly_release() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (_, ro) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"ro2","role":"readonly"})),
    )
    .await;
    let rtok = ro["token"].as_str().unwrap();
    grant(
        &app,
        &admin,
        ro["id"].as_str().unwrap(),
        "main",
        "viewer",
        false,
    )
    .await;

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/acquire",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","paths":["hb.txt"],"ttl_secs":60,"device_id":"dev-a"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "granted");

    let (s, locks) = call(
        &app,
        Method::GET,
        "/api/v1/locks?vault_id=main&paths=hb.txt",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let locks = locks.as_array().unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0]["path"], "hb.txt");
    assert_eq!(locks[0]["owner_user"], "admin");
    assert_eq!(locks[0]["owner_device"], "dev-a");

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/heartbeat",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","paths":["hb.txt"],"device_id":"wrong"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["refreshed"], 0);

    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/heartbeat",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","paths":["hb.txt"],"device_id":"dev-a"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["refreshed"], 1);

    // Read-only users cannot release or heartbeat locks.
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/locks/release",
        Some(rtok),
        Some(
            serde_json::json!({"vault_id":"main","paths":["hb.txt"],"device_id":"readonly-device"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/locks/heartbeat",
        Some(rtok),
        Some(serde_json::json!({"vault_id":"main","paths":["hb.txt"],"device_id":"dev-a"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // Owner releases and the lock disappears.
    let (s, r) = call(
        &app,
        Method::POST,
        "/api/v1/locks/release",
        Some(&admin),
        Some(serde_json::json!({"vault_id":"main","paths":["hb.txt"],"device_id":"dev-a"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["results"][0]["status"], "released");
    let (s, locks) = call(
        &app,
        Method::GET,
        "/api/v1/locks?vault_id=main",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(locks.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn set_password_admin_and_unknown_user() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (_, bob) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"bob2","role":"member"})),
    )
    .await;
    let btok = bob["token"].as_str().unwrap();

    // Non-admin cannot change another user's password.
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/set_password",
        Some(btok),
        Some(serde_json::json!({"password":"long-enough-1","username":"admin"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // Admin can set another user's password.
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/set_password",
        Some(&admin),
        Some(serde_json::json!({"password":"bob-password-2","username":"bob2"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(serde_json::json!({"username":"bob2","password":"bob-password-2"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["token"].is_string());

    // Unknown target user -> 404.
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/auth/set_password",
        Some(&admin),
        Some(serde_json::json!({"password":"whatever-123","username":"ghost"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn session_ttl_is_clamped() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/session",
        Some(&admin),
        Some(serde_json::json!({"ttl_days": 0})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["expires_in_days"], 1);

    let (s, v) = call(
        &app,
        Method::POST,
        "/api/v1/auth/session",
        Some(&admin),
        Some(serde_json::json!({"ttl_days": 99999})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["expires_in_days"], 3650);
}

#[tokio::test]
async fn user_and_vault_input_validation() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"   ","role":"member"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/admin/users",
        Some(&admin),
        Some(serde_json::json!({"username":"shorty","role":"member","password":"123"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/vaults",
        Some(&admin),
        Some(serde_json::json!({"name":"  "})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn download_headers_version_and_path_sanitizing() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = b"header test".to_vec();
    let h = put_chunk_raw(&app, &admin, &content).await;
    let m = sample_manifest("main", "Parts/Bracket.sldprt", &content, &h);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/files/download?vault_id=main&path=Parts/Bracket.sldprt")
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .body(Body::empty())
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["x-pdm-version"], "1");
    assert_eq!(
        resp.headers()["content-disposition"],
        "attachment; filename=\"Bracket.sldprt\""
    );
    assert_eq!(
        resp.headers()["x-pdm-file-hash"].to_str().unwrap(),
        blake3::hash(&content).to_hex().as_str()
    );

    // Unknown version/file -> 404.
    let (s, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=Parts/Bracket.sldprt&version=99",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/preview?vault_id=main&path=nope.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Filename is sanitized before entering the header value.
    let quote_path = "notes/a\"b.txt";
    let m = sample_manifest("main", quote_path, &content, &h);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/files/download?vault_id=main&path=notes/a%22b.txt")
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .body(Body::empty())
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.router.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()["content-disposition"],
        "attachment; filename=\"a_b.txt\""
    );
}

#[tokio::test]
async fn preview_rejects_files_over_one_mib() {
    let app = test_app();
    let admin = seed_admin(&app);
    let content = vec![b'a'; 1024 * 1024 + 1];
    let h = put_chunk_raw(&app, &admin, &content).await;
    let m = sample_manifest("main", "big.txt", &content, &h);
    let (s, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(&admin),
        Some(serde_json::json!({"manifest": m})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/preview?vault_id=main&path=big.txt",
        Some(&admin),
    )
    .await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn unknown_vault_and_update_disabled() {
    let app = test_app();
    let admin = seed_admin(&app);
    let (s, _) = call(
        &app,
        Method::GET,
        "/api/v1/files?vault_id=nope",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(
        &app,
        Method::GET,
        "/api/v1/update/latest",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Missing auth -> 401.
    let (s, _) = call(&app, Method::GET, "/api/v1/files?vault_id=main", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

fn seed_readonly(app: &TestApp) -> &'static str {
    let token = "readonly-token";
    app.db
        .create_user(
            "readonly-id",
            "viewer",
            &api::token_hash(token),
            "readonly",
            None,
        )
        .unwrap();
    token
}

#[tokio::test]
async fn readonly_manifest_commit_is_forbidden_and_creates_no_version() {
    let app = test_app();
    let admin = seed_admin(&app);
    let readonly = seed_readonly(&app);
    grant(&app, &admin, "readonly-id", "main", "viewer", false).await;
    let content = b"existing chunk";
    let hash = put_chunk_raw(&app, &admin, content).await;
    let manifest = sample_manifest("main", "protected.step", content, &hash);

    let (status, _) = call(
        &app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(readonly),
        Some(serde_json::json!({"manifest": manifest})),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(app
        .db
        .file_versions("vault-1", "protected.step")
        .unwrap()
        .is_empty());
    assert!(app.db.list_files("vault-1", true).unwrap().is_empty());
}

#[tokio::test]
async fn readonly_chunk_upload_is_forbidden_and_stores_no_chunk() {
    let app = test_app();
    let admin = seed_admin(&app);
    let readonly = seed_readonly(&app);
    let content = b"new chunk";
    let hash = blake3::hash(content).to_hex().to_string();

    assert_eq!(
        put_chunk_with_codec(&app, readonly, &hash, "none", content).await,
        StatusCode::FORBIDDEN
    );
    assert!(app.db.get_chunk(&hash).unwrap().is_none());
    let (status, _) = call_raw(
        &app,
        Method::GET,
        &format!("/api/v1/chunks/{hash}"),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn readonly_deletion_requires_admin_approval_of_current_version() {
    let app = test_app();
    let admin = seed_admin(&app);
    let readonly = seed_readonly(&app);
    grant(&app, &admin, "readonly-id", "main", "viewer", false).await;
    let path = "protected.step";
    let requests = "/api/v1/files/deletion-requests";
    let direct_delete = "/api/v1/files?vault_id=main&path=protected.step";
    let new_request = serde_json::json!({"vault_id": "main", "path": path});
    app.db
        .commit_version(
            "vault-1",
            path,
            "manifest-1",
            0,
            "hash",
            "admin-id",
            "test",
            "",
            "{}",
        )
        .unwrap();

    let (status, _) = call(&app, Method::DELETE, direct_delete, Some(readonly), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, first) = call(
        &app,
        Method::POST,
        requests,
        Some(readonly),
        Some(new_request.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(first["status"], "pending");
    assert!(first["reason"].is_null());
    let first_decision = format!("{requests}/{}", first["id"].as_str().unwrap());

    let (status, repeated) = call(
        &app,
        Method::POST,
        requests,
        Some(readonly),
        Some(new_request.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(first["id"], repeated["id"]);

    let (status, _) = call(&app, Method::DELETE, direct_delete, Some(readonly), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let approve = serde_json::json!({"approve": true});
    let (status, _) = call(
        &app,
        Method::POST,
        &first_decision,
        Some(readonly),
        Some(approve.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(app.db.list_files("vault-1", false).unwrap().len(), 1);

    app.db
        .commit_version(
            "vault-1",
            path,
            "manifest-2",
            0,
            "hash",
            "admin-id",
            "test",
            "",
            "{}",
        )
        .unwrap();
    let (status, _) = call(
        &app,
        Method::POST,
        &first_decision,
        Some(&admin),
        Some(approve.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(
        &app,
        Method::POST,
        &first_decision,
        Some(&admin),
        Some(serde_json::json!({"approve": false})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.db.list_files("vault-1", false).unwrap().len(), 1);

    let (status, current) = call(
        &app,
        Method::POST,
        requests,
        Some(readonly),
        Some(serde_json::json!({
            "vault_id": "main",
            "path": path,
            "reason": "  Superseded by the released drawing.  ",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(current["version"], 2);
    assert_eq!(current["reason"], "Superseded by the released drawing.");
    let (status, pending) = call(
        &app,
        Method::GET,
        &format!("{requests}?vault_id=main"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pending.as_array().unwrap().iter().any(|r| r == &current));

    let current_decision = format!("{requests}/{}", current["id"].as_str().unwrap());
    let (status, _) = call(
        &app,
        Method::POST,
        &current_decision,
        Some(&admin),
        Some(approve),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(app.db.list_files("vault-1", false).unwrap().is_empty());
    assert_eq!(app.db.file_versions("vault-1", path).unwrap().len(), 2);

    let (status, listed) = call(
        &app,
        Method::GET,
        &format!("{requests}?vault_id=main"),
        Some(readonly),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let listed = listed.as_array().unwrap();
    assert!(listed.iter().any(|r| r["id"] == current["id"]
        && r["status"] == "approved"
        && r["reason"] == current["reason"]));
    assert!(listed
        .iter()
        .any(|r| r["id"] == first["id"] && r["status"] == "rejected"));
}

async fn grant(app: &TestApp, admin: &str, user: &str, vault: &str, role: &str, can_delete: bool) {
    let (status, _) = call(
        app,
        Method::PUT,
        &format!("/api/v1/admin/users/{user}/vaults/{vault}"),
        Some(admin),
        Some(serde_json::json!({"role": role, "can_delete": can_delete})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

async fn commit_sample(
    app: &TestApp,
    token: &str,
    vault: &str,
    path: &str,
    content: &[u8],
    hash: &str,
) -> StatusCode {
    call(
        app,
        Method::POST,
        "/api/v1/manifests/commit",
        Some(token),
        Some(serde_json::json!({"manifest": sample_manifest(vault, path, content, hash)})),
    )
    .await
    .0
}

#[tokio::test]
async fn unassigned_vault_is_hidden_from_discovery_download_and_sync() {
    let app = test_app();
    let admin = seed_admin(&app);
    app.db.create_vault("vault-2", "shared").unwrap();
    app.db
        .create_user(
            "member-id",
            "worker",
            &api::token_hash("member-token"),
            "member",
            None,
        )
        .unwrap();
    let member = "member-token";
    grant(&app, &admin, "member-id", "shared", "editor", false).await;

    let contents = b"private drawing";
    let hash = put_chunk_raw(&app, &admin, contents).await;
    assert_eq!(
        commit_sample(&app, &admin, "main", "drawing.step", contents, &hash).await,
        StatusCode::OK
    );

    let (status, vaults) = call(&app, Method::GET, "/api/v1/vaults", Some(member), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        vaults,
        serde_json::json!([{"id":"vault-2","name":"shared"}])
    );

    for endpoint in [
        "/api/v1/files?vault_id=main",
        "/api/v1/files/download?vault_id=vault-1&path=drawing.step",
        "/api/v1/files/preview?vault_id=main&path=drawing.step",
        "/api/v1/versions?vault_id=main&path=drawing.step",
        "/api/v1/manifests?vault_id=main&path=drawing.step&version=1",
        "/api/v1/changes?vault_id=main&since_seq=0",
        "/api/v1/changes/stream?vault_id=main",
        "/api/v1/locks?vault_id=main",
        "/api/v1/files/deletion-requests?vault_id=main",
    ] {
        let (status, _) = call(&app, Method::GET, endpoint, Some(member), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{endpoint}");
    }
    for endpoint in [
        format!("/api/v1/chunks/{hash}"),
        format!("/api/v1/chunks/{hash}?vault_id=shared"),
        format!("/api/v1/chunks/{hash}?vault_id=main"),
    ] {
        let (status, _) = call_raw(&app, Method::GET, &endpoint, Some(member)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{endpoint}");
    }
    let (status, missing) = call(
        &app,
        Method::POST,
        "/api/v1/chunks/missing",
        Some(member),
        Some(serde_json::json!({"hashes":[hash]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["missing"], serde_json::json!([hash]));
    assert_eq!(
        commit_sample(&app, member, "main", "drawing.step", contents, &hash).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        commit_sample(&app, member, "shared", "copied.step", contents, &hash).await,
        StatusCode::CONFLICT
    );

    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/users/member-id/vaults/main",
        Some(member),
        Some(serde_json::json!({"role":"editor"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_can_modify_and_revoke_an_existing_users_vault_permissions() {
    let app = test_app();
    let admin = seed_admin(&app);
    app.db
        .create_user(
            "member-id",
            "worker",
            &api::token_hash("member-token"),
            "member",
            None,
        )
        .unwrap();
    let member = "member-token";
    let content = b"test drawing";
    let hash = put_chunk_raw(&app, &admin, content).await;
    assert_eq!(
        commit_sample(&app, &admin, "main", "drawing.step", content, &hash).await,
        StatusCode::OK
    );

    grant(&app, &admin, "member-id", "main", "viewer", false).await;
    let (status, _) = call_raw(
        &app,
        Method::GET,
        "/api/v1/files/download?vault_id=main&path=drawing.step",
        Some(member),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, chunk) = call_raw(
        &app,
        Method::GET,
        &format!("/api/v1/chunks/{hash}?vault_id=main"),
        Some(member),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&chunk[..], content);
    assert_eq!(
        commit_sample(&app, member, "main", "drawing.step", content, &hash).await,
        StatusCode::FORBIDDEN
    );

    let vault_id = app.db.get_vault("main").unwrap().unwrap().id;
    app.db
        .release_locks(
            &vault_id,
            &["drawing.step".to_string()],
            "admin-id",
            "dev-1",
        )
        .unwrap();
    grant(&app, &admin, "member-id", "main", "editor", false).await;
    let new_content = b"new revision";
    let new_hash = pdm_core::hash::blake3_hex(new_content);
    assert_eq!(
        put_chunk_with_codec(&app, member, &new_hash, "none", new_content).await,
        StatusCode::CREATED
    );
    assert_eq!(
        commit_sample(&app, member, "main", "drawing.step", new_content, &new_hash).await,
        StatusCode::OK
    );
    let delete = "/api/v1/files?vault_id=main&path=drawing.step&device_id=dev-1";
    let (status, _) = call(&app, Method::DELETE, delete, Some(member), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    grant(&app, &admin, "member-id", "main", "editor", true).await;
    let (status, _) = call(&app, Method::DELETE, delete, Some(member), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = call(
        &app,
        Method::PUT,
        "/api/v1/admin/users/member-id/role",
        Some(&admin),
        Some(serde_json::json!({"role":"readonly"})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        commit_sample(&app, member, "main", "drawing.step", content, &hash).await,
        StatusCode::FORBIDDEN
    );
    let (status, grants) = call(
        &app,
        Method::GET,
        "/api/v1/admin/users/member-id/vaults",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        grants,
        serde_json::json!([{"vault_id":"vault-1","role":"viewer","can_delete":false}])
    );

    let stream = tower::ServiceExt::oneshot(
        app.router.clone(),
        Request::get("/api/v1/changes/stream?vault_id=main")
            .header(header::AUTHORIZATION, "Bearer member-token")
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    let mut stream = stream.into_body().into_data_stream();
    use futures::StreamExt;
    assert!(stream
        .next()
        .await
        .unwrap()
        .unwrap()
        .starts_with(b"event: ready"));
    let (status, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/admin/users/member-id/vaults/main",
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .is_none()
    );
    let (status, vaults) = call(&app, Method::GET, "/api/v1/vaults", Some(member), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(vaults, serde_json::json!([]));
}

#[tokio::test]
async fn upgrade_preserves_existing_access_and_indexes_historical_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("pdm.db");
    let store = ManifestStore::new(tmp.path().join("manifests"));
    let contents = b"legacy drawing";
    let hash = pdm_core::hash::blake3_hex(contents);
    let manifest: pdm_core::manifest::Manifest =
        serde_json::from_value(sample_manifest("main", "drawing.step", contents, &hash)).unwrap();
    let manifest_hash = manifest.manifest_hash().unwrap();
    store
        .put(&manifest_hash, &manifest.canonical_json().unwrap())
        .unwrap();
    LocalBlobStore::new(tmp.path().join("blobs"))
        .put(&hash, contents)
        .unwrap();
    {
        let db = Db::open(&db_path).unwrap();
        db.create_vault("vault-1", "main").unwrap();
        db.create_user(
            "admin-id",
            "admin",
            &api::token_hash("admin-token"),
            "admin",
            None,
        )
        .unwrap();
        db.create_user(
            "member-id",
            "member",
            &api::token_hash("member-token"),
            "member",
            None,
        )
        .unwrap();
        db.create_user(
            "viewer-id",
            "viewer",
            &api::token_hash("viewer-token"),
            "readonly",
            None,
        )
        .unwrap();
        db.put_chunk(
            &hash,
            contents.len() as i64,
            contents.len() as i64,
            "none",
            &hash,
        )
        .unwrap();
        db.commit_version(
            "vault-1",
            "drawing.step",
            &manifest_hash,
            contents.len() as i64,
            &hash,
            "admin-id",
            "test",
            "",
            "{}",
        )
        .unwrap();
        db.mark_deleted("vault-1", "drawing.step").unwrap();
    }
    // Recreate the pre-upgrade schema while keeping the seeded data intact.
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "DROP TABLE staged_chunks; DROP TABLE vault_chunks;
         DROP TABLE vault_memberships; DROP TABLE permission_migrations;",
        )
        .unwrap();

    let app = test_app_at(tmp);
    app.db.migrate_vault_chunks(&store).unwrap();
    app.db.migrate_vault_chunks(&store).unwrap();
    let (status, chunk) = call_raw(
        &app,
        Method::GET,
        &format!("/api/v1/chunks/{hash}"),
        Some("viewer-token"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&chunk[..], contents);
    let (status, grants) = call(
        &app,
        Method::GET,
        "/api/v1/admin/users/member-id/vaults",
        Some("admin-token"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        grants,
        serde_json::json!([{"vault_id":"vault-1","role":"editor","can_delete":true}])
    );
    let (status, _) = call(
        &app,
        Method::DELETE,
        "/api/v1/admin/users/member-id/vaults/main",
        Some("admin-token"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    app.db.create_vault("vault-2", "new").unwrap();
    let reopened = Db::open(&db_path).unwrap();
    assert_eq!(reopened.list_vaults().unwrap().len(), 2);
    let (_, vaults) = call(
        &app,
        Method::GET,
        "/api/v1/vaults",
        Some("member-token"),
        None,
    )
    .await;
    assert_eq!(vaults, serde_json::json!([]));
    let (_, vaults) = call(
        &app,
        Method::GET,
        "/api/v1/vaults",
        Some("viewer-token"),
        None,
    )
    .await;
    assert_eq!(vaults, serde_json::json!([{"id":"vault-1","name":"main"}]));
}

#[tokio::test]
async fn storage_and_backup_api_requires_admin_for_every_route() {
    let app = test_app();
    let admin = seed_admin(&app);
    for role in ["member", "readonly"] {
        app.db
            .create_user(role, role, &api::token_hash(role), role, None)
            .unwrap();
    }
    let routes = [
        (Method::GET, "/api/v1/admin/storage"),
        (Method::GET, "/api/v1/admin/storage/vaults"),
        (Method::GET, "/api/v1/admin/backups"),
        (Method::POST, "/api/v1/admin/storage/refresh"),
        (Method::POST, "/api/v1/admin/backups/create"),
        (Method::POST, "/api/v1/admin/backups/snapshot-1/verify"),
        (Method::POST, "/api/v1/admin/backups/gc/dry-run"),
    ];
    for (method, uri) in routes {
        assert_eq!(
            call(&app, method.clone(), uri, None, None).await.0,
            StatusCode::UNAUTHORIZED
        );
        for role in ["member", "readonly"] {
            assert_eq!(
                call(&app, method.clone(), uri, Some(role), None).await.0,
                StatusCode::FORBIDDEN
            );
        }
        let expected = match method {
            Method::GET => StatusCode::OK,
            _ if uri.ends_with("/refresh") => StatusCode::ACCEPTED,
            _ => StatusCode::CONFLICT, // no destination configured
        };
        assert_eq!(
            call(&app, method, uri, Some(&admin), None).await.0,
            expected
        );
    }
}

#[tokio::test]
async fn backup_api_runs_jobs_and_rejects_overlapping_operations() {
    let tmp = tempfile::tempdir().unwrap();
    let destination = tmp.path().join("backups");
    let live = tmp.path().join("live");
    std::fs::create_dir(&live).unwrap();
    let app = test_app_with_backups(tempfile::tempdir_in(live).unwrap(), Some(destination));
    let token = seed_admin(&app);
    let uri = "/api/v1/admin/backups";
    let (status, operation) = call(
        &app,
        Method::POST,
        &format!("{uri}/create"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    // The single-threaded Tokio runtime has not yielded to the spawned job yet.
    let (status, _) = call(
        &app,
        Method::POST,
        &format!("{uri}/gc/dry-run"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let wait = |id: String| {
        let app = &app;
        let token = &token;
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let (_, data) = call(app, Method::GET, uri, Some(token), None).await;
                    if data["last_operation"]["id"] == id && data["refreshing"] == false {
                        return data;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap()
        }
    };
    let data = wait(operation["id"].as_str().unwrap().into()).await;
    assert_eq!(data["last_operation"]["error"], serde_json::Value::Null);
    assert_eq!(data["retained_snapshots"], 1);
    let snapshot = data["last_success"]["id"].as_str().unwrap();
    let (status, verify) = call(
        &app,
        Method::POST,
        &format!("{uri}/{snapshot}/verify"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let data = wait(verify["id"].as_str().unwrap().into()).await;
    assert_eq!(data["inventory"]["snapshots"][0]["id"], snapshot);
    assert!(data["inventory"]["snapshots"][0]["verification"]["at"].is_number());
    let (status, operation) = call(
        &app,
        Method::POST,
        &format!("{uri}/gc/dry-run"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let data = wait(operation["id"].as_str().unwrap().into()).await;
    assert_eq!(data["last_operation"]["result"]["dry_run"], true);
}

#[tokio::test]
async fn a_retry_with_a_different_encoding_keeps_chunk_metadata_consistent() {
    let app = test_app();
    let admin = seed_admin(&app);
    let payload = b"same bytes with multiple encodings";
    let hash = pdm_core::hash::blake3_hex(payload);
    let blobs = LocalBlobStore::new(app._tmp.path().join("blobs"));
    // Simulate an upload interrupted after publishing the raw blob but
    // before inserting its row in SQLite.
    blobs.put(&hash, payload).unwrap();
    let body = zstd::encode_all(&payload[..], 3).unwrap();
    let uri = format!("/api/v1/chunks/{hash}?codec=zstd");
    let request = Request::put(uri)
        .header(header::AUTHORIZATION, format!("Bearer {admin}"))
        .body(Body::from(body))
        .unwrap();
    let result = tower::ServiceExt::oneshot(app.router.clone(), request)
        .await
        .unwrap();
    assert_eq!(result.status(), StatusCode::CREATED);
    let chunk = app.db.get_chunk(&hash).unwrap().unwrap();
    assert_eq!(chunk.codec, "none");
    assert_eq!(chunk.stored_size, payload.len() as i64);
    assert_eq!(blobs.get(&hash).unwrap(), payload);
}
