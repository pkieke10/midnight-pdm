//! Chunk upload/download with content verification.

use axum::body::Bytes;
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use pdm_core::hash::is_blake3_hex;

use std::collections::HashMap;
use std::io::Read;

use super::dto::{MissingChunksReq, MissingChunksResp};
use super::{
    err, is_admin, not_found, readable_vault, require_writer, writable_vault, AppState, AuthUser,
};
use serde::Deserialize;

/// Maximum wire/stored size of one chunk body.
const MAX_CHUNK_BODY: usize = 64 * 1024 * 1024;
/// Maximum decompressed raw size of one chunk (guards against zstd bombs).
const MAX_CHUNK_RAW: u64 = 64 * 1024 * 1024;

fn chunk_upload_vault(
    state: &AppState,
    auth: &AuthUser,
    vault: Option<&str>,
) -> Result<Option<String>, (StatusCode, String)> {
    if let Some(vault) = vault {
        return writable_vault(state, &auth.0, vault).map(Some);
    }
    // Older daemons omit the vault from chunk requests.
    require_writer(&auth.0)?;
    if !state.db.can_write_any_vault(&auth.0.id).map_err(err)? {
        return Err((
            StatusCode::FORBIDDEN,
            "vault editor permission required".into(),
        ));
    }
    Ok(None)
}

/// Return the subset of requested chunk hashes not yet stored.
pub async fn missing_chunks(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<MissingChunksReq>,
) -> Result<Json<MissingChunksResp>, (StatusCode, String)> {
    let vault = chunk_upload_vault(&state, &auth, req.vault_id.as_deref())?;
    let missing = if is_admin(&auth.0) {
        state.db.missing_chunks(&req.hashes)
    } else {
        state
            .db
            .missing_chunks_for_writer(&auth.0.id, vault.as_deref(), &req.hashes)
    }
    .map_err(err)?;
    Ok(Json(MissingChunksResp { missing }))
}

/// Decode a chunk body (zstd or raw) with a hard cap on the decoded size.
fn decode_body_limited(
    body: &[u8],
    codec: &str,
    max_raw: u64,
) -> Result<Vec<u8>, (StatusCode, String)> {
    match codec {
        "none" => Ok(body.to_vec()),
        "zstd" => {
            let decoder = zstd::stream::Decoder::new(body)
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("zstd decode: {e}")))?;
            let mut raw = Vec::new();
            decoder
                .take(max_raw.saturating_add(1))
                .read_to_end(&mut raw)
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("zstd decode: {e}")))?;
            if raw.len() as u64 > max_raw {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "chunk decompressed size exceeds limit".into(),
                ));
            }
            Ok(raw)
        }
        _ => Err((StatusCode::BAD_REQUEST, "codec must be zstd|none".into())),
    }
}

/// Upload a chunk. `hash` path param = BLAKE3 of the *uncompressed* chunk.
/// Query `codec=zstd|none` describes the wire/storage encoding of the body.
pub async fn put_chunk(
    State(state): State<AppState>,
    auth: AuthUser,
    AxPath(hash): AxPath<String>,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    chunk_upload_vault(&state, &auth, q.get("vault_id").map(String::as_str))?;
    if !is_blake3_hex(&hash) {
        return Err((StatusCode::BAD_REQUEST, "invalid chunk hash".into()));
    }
    let codec = q.get("codec").map(String::as_str).unwrap_or("zstd");
    if !matches!(codec, "zstd" | "none") {
        return Err((StatusCode::BAD_REQUEST, "codec must be zstd|none".into()));
    }
    if body.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty chunk".into()));
    }
    if body.len() > MAX_CHUNK_BODY {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "chunk too large".into()));
    }
    // Verify content: decode if zstd, then check blake3 == hash.
    let raw = decode_body_limited(&body, codec, MAX_CHUNK_RAW)?;
    let actual = blake3::hash(&raw).to_hex().to_string();
    if actual != hash {
        return Err((StatusCode::BAD_REQUEST, "chunk hash mismatch".into()));
    }
    let installed = state.blobs.put_if_absent(&hash, &body).map_err(err)?;
    // Concurrent clients may send the same raw hash with different encodings.
    // SQLite must describe the bytes that won the immutable filesystem write.
    if installed {
        state
            .db
            .put_chunk(&hash, raw.len() as i64, body.len() as i64, codec, &hash)
            .map_err(err)?;
    } else if !state.db.chunk_exists(&hash).map_err(err)? {
        // A concurrent writer may have installed the object without reaching
        // SQLite yet, or the previous writer may have stopped partway.
        let stored = state.blobs.get(&hash).map_err(err)?;
        let stored_codec = if stored == body {
            codec
        } else if stored == raw {
            "none"
        } else {
            let decoded = decode_body_limited(&stored, "zstd", MAX_CHUNK_RAW)
                .map_err(|(_, message)| err(anyhow::anyhow!("stored chunk {hash}: {message}")))?;
            if decoded != raw {
                return Err(err(anyhow::anyhow!(
                    "stored chunk {hash} failed integrity verification"
                )));
            }
            "zstd"
        };
        state
            .db
            .put_chunk(
                &hash,
                raw.len() as i64,
                stored.len() as i64,
                stored_codec,
                &hash,
            )
            .map_err(err)?;
    }
    if !is_admin(&auth.0) {
        state.db.stage_chunk(&auth.0.id, &hash).map_err(err)?;
    }
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub(super) struct ChunkQuery {
    vault_id: Option<String>,
}

/// Fetch the stored (still encoded) bytes for a chunk plus its codec header.
pub(super) async fn get_chunk(
    State(state): State<AppState>,
    auth: AuthUser,
    AxPath(hash): AxPath<String>,
    Query(q): Query<ChunkQuery>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    if !is_blake3_hex(&hash) {
        return Err(not_found("chunk not found"));
    }
    let vault = q
        .vault_id
        .as_deref()
        .map(|vault| readable_vault(&state, &auth.0, vault))
        .transpose()?;
    if !is_admin(&auth.0)
        && !state
            .db
            .can_read_chunk(&auth.0.id, vault.as_deref(), &hash)
            .map_err(err)?
    {
        return Err(not_found("chunk not found"));
    }
    let data = state
        .blobs
        .get(&hash)
        .map_err(|_| not_found("chunk not found"))?;
    let codec = state
        .db
        .get_chunk(&hash)
        .map_err(err)?
        .map(|c| c.codec)
        .unwrap_or_else(|| "zstd".to_string());
    let mut resp = data.into_response();
    let codec_value =
        HeaderValue::from_str(&codec).unwrap_or_else(|_| HeaderValue::from_static("zstd"));
    resp.headers_mut().insert("x-pdm-codec", codec_value);
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_body_handles_raw_and_zstd() {
        let raw = b"hello chunk payload";
        let compressed = zstd::stream::encode_all(&raw[..], 3).unwrap();
        assert_eq!(decode_body_limited(raw, "none", 1024).unwrap(), raw);
        assert_eq!(decode_body_limited(&compressed, "zstd", 1024).unwrap(), raw);
    }

    #[test]
    fn decode_body_rejects_bad_inputs() {
        let (s, _) = decode_body_limited(b"x", "gzip", 1024).unwrap_err();
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = decode_body_limited(b"not zstd", "zstd", 1024).unwrap_err();
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let compressed = zstd::stream::encode_all(&b"0123456789"[..], 3).unwrap();
        let (s, _) = decode_body_limited(&compressed, "zstd", 4).unwrap_err();
        assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    }
}
