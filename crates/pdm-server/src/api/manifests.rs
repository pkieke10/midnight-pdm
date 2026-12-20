//! Manifest commit endpoint.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use pdm_core::manifest::Manifest;
use pdm_core::path::RelPath;

use super::dto::{CommitManifestReq, CommitManifestResp};
use super::{err, is_admin, notify, writable_vault, AppState, AuthUser};

/// Structural validation of a client-supplied manifest before it is stored.
/// Keeps malformed hashes out of header values and verifies that chunks
/// tile the declared file size exactly.
pub(crate) fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.schema_version != 1 {
        return Err("unsupported schema_version".into());
    }
    RelPath::new(&manifest.rel_path).map_err(|e| format!("invalid rel_path: {e}"))?;
    if !pdm_core::hash::is_blake3_hex(&manifest.file_hash) {
        return Err("invalid file_hash".into());
    }
    let mut expected_offset = 0u64;
    for chunk in &manifest.chunks {
        if !pdm_core::hash::is_blake3_hex(&chunk.hash) {
            return Err(format!("invalid chunk hash: {:?}", chunk.hash));
        }
        if chunk.len == 0 {
            return Err("empty chunk entry".into());
        }
        if chunk.offset != expected_offset {
            return Err(format!(
                "non-contiguous chunk offset: expected {expected_offset}, got {}",
                chunk.offset
            ));
        }
        expected_offset = expected_offset
            .checked_add(chunk.len)
            .ok_or_else(|| "chunk lengths overflow".to_string())?;
    }
    if manifest.file_size != expected_offset {
        return Err(format!(
            "file_size {} does not match chunk total {expected_offset}",
            manifest.file_size
        ));
    }
    Ok(())
}

pub async fn commit_manifest(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CommitManifestReq>,
) -> Result<Json<CommitManifestResp>, (StatusCode, String)> {
    let manifest: Manifest = serde_json::from_value(req.manifest)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    validate_manifest(&manifest).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let vault_id = writable_vault(&state, &auth.0, &manifest.vault_id)?;

    if !state
        .db
        .owns_active_lock(
            &vault_id,
            &manifest.rel_path,
            &auth.0.id,
            &manifest.device_id,
        )
        .map_err(err)?
    {
        return Err((
            StatusCode::LOCKED,
            "an active lock on this file and device is required to check in".into(),
        ));
    }

    // All referenced chunks must exist.
    let hashes: Vec<String> = manifest.chunks.iter().map(|c| c.hash.clone()).collect();
    let missing = if is_admin(&auth.0) {
        state.db.missing_chunks(&hashes)
    } else {
        state
            .db
            .missing_chunks_for_writer(&auth.0.id, None, &hashes)
    }
    .map_err(err)?;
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
        .commit_version_with_chunks(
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
            &hashes,
        )
        .map_err(err)?;
    notify(&state, &vault_id);
    Ok(Json(CommitManifestResp {
        version,
        manifest_hash,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdm_core::manifest::{ChunkEntry, ChunkerInfo};

    fn manifest() -> Manifest {
        Manifest {
            schema_version: 1,
            vault_id: "v".into(),
            rel_path: "Parts/Bracket.sldprt".into(),
            version: 0,
            parent_manifest_hash: String::new(),
            file_hash: "a".repeat(64),
            file_size: 30,
            chunker: ChunkerInfo {
                algorithm: "fastcdc-v2020".into(),
                min_bytes: 1,
                avg_bytes: 2,
                max_bytes: 3,
            },
            chunks: vec![
                ChunkEntry {
                    hash: "b".repeat(64),
                    offset: 0,
                    len: 10,
                },
                ChunkEntry {
                    hash: "c".repeat(64),
                    offset: 10,
                    len: 20,
                },
            ],
            author: "u".into(),
            device_id: "d".into(),
            timestamp_unix: 0,
            comment: String::new(),
        }
    }

    #[test]
    fn accepts_valid_manifest() {
        assert!(validate_manifest(&manifest()).is_ok());
    }

    #[test]
    fn accepts_empty_file_manifest() {
        let mut m = manifest();
        m.chunks.clear();
        m.file_size = 0;
        assert!(validate_manifest(&m).is_ok());
    }

    #[test]
    fn rejects_structural_problems() {
        let mut m = manifest();
        m.schema_version = 2;
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.rel_path = "../escape".into();
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.file_hash = "not-a-hash".into();
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.chunks[0].hash = "../bad".into();
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.chunks[1].offset = 11;
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.file_size = 29;
        assert!(validate_manifest(&m).is_err());

        let mut m = manifest();
        m.chunks[0].len = 0;
        assert!(validate_manifest(&m).is_err());
    }
}
