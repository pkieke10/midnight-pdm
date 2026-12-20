//! File/version/change listing, manifest fetch, delete.

use axum::extract::{Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use pdm_core::manifest::Manifest;
use serde::Deserialize;

use super::dto::{ChangeDto, ChangesQuery, FileDto, ListFilesQuery, PathQuery, VersionDto};
use super::{err, is_admin, not_found, notify, readable_vault, vault_access, AppState, AuthUser};

pub async fn delete_file(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<PathQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    let access = vault_access(&state, &auth.0, &q.vault_id)?;
    if !access.delete {
        return Err((
            StatusCode::FORBIDDEN,
            "deletion permission required; submit a request at POST /api/v1/files/deletion-requests"
                .into(),
        ));
    }
    let vault_id = access.vault_id;
    let active_locks = state
        .db
        .get_locks(&vault_id, Some(std::slice::from_ref(&q.path)))
        .map_err(err)?;
    let owns_lock = match q.device_id.as_deref() {
        Some(device_id) => state
            .db
            .owns_active_lock(&vault_id, &q.path, &auth.0.id, device_id)
            .map_err(err)?,
        None => false,
    };
    if !active_locks.is_empty() && !owns_lock {
        return Err((
            StatusCode::LOCKED,
            "another device holds the file lock".into(),
        ));
    }
    if !is_admin(&auth.0) && !owns_lock {
        return Err((
            StatusCode::LOCKED,
            "lock this file before deleting it".into(),
        ));
    }
    state.db.mark_deleted(&vault_id, &q.path).map_err(err)?;
    notify(&state, &vault_id);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_files(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ListFilesQuery>,
) -> Result<Json<Vec<FileDto>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let files = state
        .db
        .list_files(&vault_id, q.include_deleted)
        .map_err(err)?;
    Ok(Json(
        files
            .into_iter()
            .map(|f| FileDto {
                rel_path: f.rel_path,
                latest_version: f.latest_version,
                latest_manifest: f.latest_manifest,
                is_deleted: f.is_deleted,
                updated_at: f.updated_at,
            })
            .collect(),
    ))
}

pub async fn file_versions(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<PathQuery>,
) -> Result<Json<Vec<VersionDto>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let versions = state.db.file_versions(&vault_id, &q.path).map_err(err)?;
    Ok(Json(
        versions
            .into_iter()
            .map(|v| VersionDto {
                version: v.version,
                manifest_hash: v.manifest_hash,
                file_size: v.file_size,
                file_hash: v.file_hash,
                author_user_id: v.author_user_id,
                device_id: v.device_id,
                comment: v.comment,
                created_at: v.created_at,
            })
            .collect(),
    ))
}

pub async fn get_manifest(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<PathQueryVersion>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let v = state
        .db
        .get_version(&vault_id, &q.path, q.version)
        .map_err(err)?
        .ok_or_else(|| not_found("version not found"))?;
    let bytes = state
        .manifests
        .get(&v.manifest_hash)
        .map_err(|_| not_found("manifest not found"))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

#[derive(Deserialize)]
pub struct PathQueryVersion {
    pub vault_id: String,
    pub path: String,
    pub version: i64,
}

pub async fn changes(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ChangesQuery>,
) -> Result<Json<Vec<ChangeDto>>, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let rows = state
        .db
        .changes_since(&vault_id, q.since_seq, q.limit)
        .map_err(err)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| ChangeDto {
                seq: r.seq,
                rel_path: r.rel_path,
                event_type: r.event_type,
                payload: serde_json::from_str(&r.payload_json).unwrap_or(serde_json::json!({})),
                created_at: r.created_at,
            })
            .collect(),
    ))
}

// ---------- file download / preview ----------

#[derive(Deserialize)]
pub struct FileDataQuery {
    pub vault_id: String,
    pub path: String,
    /// Optional explicit version; defaults to latest.
    pub version: Option<i64>,
}

/// Resolve (vault, path, version) -> (VersionRow, Manifest).
async fn resolve_file_manifest(
    state: &AppState,
    vault_id: &str,
    path: &str,
    version: Option<i64>,
) -> Result<(crate::db::VersionRow, Manifest), (StatusCode, String)> {
    let version = match version {
        Some(v) => v,
        None => state
            .db
            .get_file(vault_id, path)
            .map_err(err)?
            .map(|f| f.latest_version)
            .ok_or_else(|| not_found("file not found"))?,
    };
    let v = state
        .db
        .get_version(vault_id, path, version)
        .map_err(err)?
        .ok_or_else(|| not_found("version not found"))?;
    let bytes = state
        .manifests
        .get(&v.manifest_hash)
        .map_err(|_| not_found("manifest not found"))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((v, manifest))
}

type ChunkItem = (pdm_core::manifest::ChunkEntry, Vec<u8>, String);

/// Fetch every chunk referenced by `manifest` from the blob store,
/// retaining the stored bytes and their codec. Caller streams/verifies.
fn load_chunk_items(
    state: &AppState,
    manifest: &Manifest,
) -> Result<Vec<ChunkItem>, (StatusCode, String)> {
    let mut items = Vec::with_capacity(manifest.chunks.len());
    for c in &manifest.chunks {
        let stored = state
            .blobs
            .get(&c.hash)
            .map_err(|_| (StatusCode::CONFLICT, format!("missing chunk {}", c.hash)))?;
        let codec = state
            .db
            .get_chunk(&c.hash)
            .map_err(err)?
            .map(|r| r.codec)
            .unwrap_or_else(|| "zstd".into());
        items.push((c.clone(), stored, codec));
    }
    Ok(items)
}

/// Decode one stored chunk and verify length + BLAKE3 hash.
fn decode_chunk(
    entry: &pdm_core::manifest::ChunkEntry,
    stored: &[u8],
    codec: &str,
) -> Result<Vec<u8>, (StatusCode, String)> {
    let raw = if codec == "zstd" {
        zstd::stream::decode_all(stored)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("zstd: {e}")))?
    } else {
        stored.to_vec()
    };
    if raw.len() as u64 != entry.len {
        return Err((
            StatusCode::CONFLICT,
            format!("chunk {} length mismatch", entry.hash),
        ));
    }
    if blake3::hash(&raw).to_hex().as_str() != entry.hash {
        return Err((
            StatusCode::CONFLICT,
            format!("chunk {} hash mismatch", entry.hash),
        ));
    }
    Ok(raw)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Make a filename safe to embed in a quoted Content-Disposition value.
fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '\\' | '/' | ';') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// Download a file version assembled from CAS chunks (streamed).
/// `GET /api/v1/files/download?vault_id=&path=&version=`
pub async fn download_file(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<FileDataQuery>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let (v, manifest) = resolve_file_manifest(&state, &vault_id, &q.path, q.version).await?;
    let items = load_chunk_items(&state, &manifest)?;
    let file_hash = manifest.file_hash.clone();
    let name = sanitize_filename(basename(&q.path));

    let stream = async_stream::stream! {
        for (entry, stored, codec) in items {
            match decode_chunk(&entry, &stored, &codec) {
                Ok(raw) => yield Ok::<_, std::io::Error>(axum::body::Bytes::from(raw)),
                Err((_, msg)) => {
                    yield Err(std::io::Error::new(std::io::ErrorKind::InvalidData, msg));
                    return;
                }
            }
        }
    };
    let mut resp = axum::body::Body::from_stream(stream).into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    if let Ok(value) = HeaderValue::from_str(&v.version.to_string()) {
        headers.insert("x-pdm-version", value);
    }
    if let Ok(value) = HeaderValue::from_str(&file_hash) {
        headers.insert("x-pdm-file-hash", value);
    }
    Ok(resp)
}

/// Preview a file version as text — only for plausible text files <= 1 MiB.
/// `GET /api/v1/files/preview?vault_id=&path=&version=`
pub async fn preview_file(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<FileDataQuery>,
) -> Result<axum::response::Response, (StatusCode, String)> {
    const MAX_PREVIEW: u64 = 1024 * 1024;
    let vault_id = readable_vault(&state, &auth.0, &q.vault_id)?;
    let (_, manifest) = resolve_file_manifest(&state, &vault_id, &q.path, q.version).await?;
    if manifest.file_size > MAX_PREVIEW {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "file too large to preview ({} bytes > {MAX_PREVIEW})",
                manifest.file_size
            ),
        ));
    }
    let items = load_chunk_items(&state, &manifest)?;
    let mut bytes = Vec::with_capacity(manifest.file_size as usize);
    for (entry, stored, codec) in &items {
        bytes.extend_from_slice(&decode_chunk(entry, stored, codec)?);
    }
    // reject binary-looking content (NUL byte in first 8 KiB)
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "binary file — use download instead".into(),
        ));
    }
    if blake3::hash(&bytes).to_hex().as_str() != manifest.file_hash {
        return Err((StatusCode::CONFLICT, "assembled file hash mismatch".into()));
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basename_and_filename_sanitizing() {
        assert_eq!(basename("Parts/Bracket.sldprt"), "Bracket.sldprt");
        assert_eq!(basename("flat.txt"), "flat.txt");
        assert_eq!(
            sanitize_filename("bad\"name\r\n;evil\\x"),
            "bad_name___evil_x"
        );
        assert_eq!(sanitize_filename("Bracket.sldprt"), "Bracket.sldprt");
    }
}
