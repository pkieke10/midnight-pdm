//! Chunk upload/download with content verification.

use axum::body::Bytes;
use axum::extract::{Path as AxPath, Query, State};

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use std::collections::HashMap;

use super::dto::{MissingChunksReq, MissingChunksResp};
use super::{err, not_found, AppState, AuthUser};

pub async fn missing_chunks(
    State(state): State<AppState>,
    _auth: AuthUser,
    Json(req): Json<MissingChunksReq>,
) -> Result<Json<MissingChunksResp>, (StatusCode, String)> {
    let missing = state.db.missing_chunks(&req.hashes).map_err(err)?;
    Ok(Json(MissingChunksResp { missing }))
}

/// Upload a chunk. `hash` path param = BLAKE3 of the *uncompressed* chunk.
/// Query `codec=zstd|none` describes the wire/storage encoding of the body.
pub async fn put_chunk(
    State(state): State<AppState>,
    _auth: AuthUser,
    AxPath(hash): AxPath<String>,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    let codec = q.get("codec").map(String::as_str).unwrap_or("zstd");
    if !["zstd", "none"].contains(&codec) {
        return Err((StatusCode::BAD_REQUEST, "codec must be zstd|none".into()));
    }
    if body.is_empty() || body.len() > 64 * 1024 * 1024 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "bad chunk size".into()));
    }
    // Verify content: decode if zstd, then check blake3 == hash.
    let raw = if codec == "zstd" {
        zstd::stream::decode_all(&body[..])
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("zstd decode: {e}")))?
    } else {
        body.to_vec()
    };
    let actual = blake3::hash(&raw).to_hex().to_string();
    if actual != hash {
        return Err((StatusCode::BAD_REQUEST, "chunk hash mismatch".into()));
    }
    state.blobs.put(&hash, &body).map_err(err)?;
    state
        .db
        .put_chunk(&hash, raw.len() as i64, body.len() as i64, codec, &hash)
        .map_err(err)?;
    Ok(StatusCode::CREATED)
}

pub async fn get_chunk(
    State(state): State<AppState>,
    _auth: AuthUser,
    AxPath(hash): AxPath<String>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let data = state
        .blobs
        .get(&hash)
        .map_err(|_| not_found("chunk not found"))?;
    let codec = state
        .db
        .get_chunk(&hash)
        .map_err(err)?
        .map(|c| c.codec)
        .unwrap_or_else(|| "zstd".into());
    let mut resp = data.into_response();
    resp.headers_mut()
        .insert("x-pdm-codec", codec.parse().unwrap());
    Ok(resp)
}
