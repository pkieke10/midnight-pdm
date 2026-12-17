//! Manifest commit endpoint.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use pdm_core::manifest::Manifest;
use pdm_core::path::RelPath;

use super::dto::{CommitManifestReq, CommitManifestResp};
use super::{err, notify, resolve_vault, AppState, AuthUser};

pub async fn commit_manifest(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CommitManifestReq>,
) -> Result<Json<CommitManifestResp>, (StatusCode, String)> {
    let manifest: Manifest = serde_json::from_value(req.manifest)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if manifest.schema_version != 1 {
        return Err((StatusCode::BAD_REQUEST, "unsupported schema_version".into()));
    }
    // Reject path traversal / absolute paths before they enter the change log.
    RelPath::new(&manifest.rel_path)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid rel_path: {e}")))?;
    let vault_id = resolve_vault(&state, &manifest.vault_id)?;

    // All referenced chunks must exist.
    let hashes: Vec<String> = manifest.chunks.iter().map(|c| c.hash.clone()).collect();
    let missing = state.db.missing_chunks(&hashes).map_err(err)?;
    if !missing.is_empty() {
        return Err((
            StatusCode::CONFLICT,
            format!("missing chunks: {}", missing.join(",")),
        ));
    }

    let canonical = manifest
        .canonical_json()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let manifest_hash = blake3::hash(&canonical).to_hex().to_string();
    state
        .manifests
        .put(&manifest_hash, &canonical)
        .map_err(err)?;

    let device_id = if manifest.device_id.is_empty() {
        "unknown".to_string()
    } else {
        manifest.device_id.clone()
    };
    let comment = manifest.comment.clone();
    let version = state
        .db
        .commit_version(
            &vault_id,
            &manifest.rel_path,
            &manifest_hash,
            manifest.file_size as i64,
            &manifest.file_hash,
            &auth.0.id,
            &device_id,
            &comment,
            &serde_json::json!({
                "manifest_hash": manifest_hash,
                "file_size": manifest.file_size,
                "file_hash": manifest.file_hash,
                "author": manifest.author,
            })
            .to_string(),
        )
        .map_err(err)?;
    notify(&state, &vault_id);
    Ok(Json(CommitManifestResp {
        version,
        manifest_hash,
    }))
}
