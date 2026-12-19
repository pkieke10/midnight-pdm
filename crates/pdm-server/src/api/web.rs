//! Embedded web UI static assets, SSE change stream, update-check proxy.

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct ChangesStreamQuery {
    pub vault_id: String,
}
use tokio::sync::broadcast;

use super::{AppState, AuthUser};

pub async fn changes_stream(
    State(state): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<ChangesStreamQuery>,
) -> Sse<impl futures::Stream<Item = Result<Event, std::convert::Infallible>>> {
    // Resolve name->id so events (which carry canonical ids) match.
    let resolved = state
        .db
        .get_vault(&q.vault_id)
        .ok()
        .flatten()
        .map(|v| v.id)
        .unwrap_or_else(|| q.vault_id.clone());
    let vault_id = resolved;
    let mut rx = state.events.subscribe();
    let stream = async_stream::stream! {
        yield Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"));
        loop {
            match rx.recv().await {
                Ok(vault) => {
                    if vault == vault_id {
                        yield Ok(Event::default().event("changed").data(vault));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Emit the subscribed vault id so clients treat it as a
                    // normal invalidation ("*" never matched any vault id).
                    yield Ok(Event::default().event("changed").data(vault_id.clone()));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ---------- embedded web UI (Vite + React SPA built into webui/dist) ----------

/// Embedded SPA assets. `build.rs` guarantees `webui/dist` exists (real
/// build output in releases, stub page otherwise).
#[derive(rust_embed::RustEmbed)]
#[folder = "../../webui/dist"]
struct WebUi;

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn serve_embedded(name: &str) -> Option<axum::response::Response> {
    WebUi::get(name).map(|f| {
        (
            [(header::CONTENT_TYPE, content_type(name))],
            f.data.into_owned(),
        )
            .into_response()
    })
}

/// `/ui` root — always the SPA shell.
pub(crate) async fn web_ui_root() -> axum::response::Response {
    serve_embedded("index.html").unwrap_or_else(|| {
        (StatusCode::INTERNAL_SERVER_ERROR, "webui not embedded").into_response()
    })
}

/// `/ui/<asset path>` — SPA fallback to index.html for client routes.
pub(crate) async fn web_index(
    axum::extract::Path(path): axum::extract::Path<String>,
) -> axum::response::Response {
    let name = path.trim_start_matches('/').to_string();
    if !name.is_empty() {
        if let Some(resp) = serve_embedded(&name) {
            return resp;
        }
        // unknown asset -> index.html only for extensionless paths (SPA routes)
        if name.contains('.') {
            return (StatusCode::NOT_FOUND, "not found").into_response();
        }
    }
    serve_embedded("index.html").unwrap_or_else(|| {
        (StatusCode::INTERNAL_SERVER_ERROR, "webui not embedded").into_response()
    })
}

/// Legacy logo route — the SPA references /ui/logo.png.
pub(crate) async fn web_logo_png() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/png")],
        include_bytes!("../../../../assets/midnight-pdm-256.png"),
    )
}

// ---------- update check (GitHub releases proxy) ----------

/// Latest GitHub release for the configured repo, cached ~5 minutes.
/// Returns { tag, url, published_at, assets: [{name, url, size}] }.
pub async fn update_latest(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let repo = state.config.update_github_repo.trim().to_string();
    if repo.is_empty() {
        return Err((StatusCode::NOT_FOUND, "update checks disabled".into()));
    }
    {
        let cache = state
            .update_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((ts, v)) = cache.as_ref() {
            if ts.elapsed() < std::time::Duration::from_secs(300) {
                return Ok(Json(v.clone()));
            }
        }
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("midnight-pdm-server")
        .build()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("github: {e}")))?;
    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("github returned {}", resp.status()),
        ));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("github json: {e}")))?;
    let out = serde_json::json!({
        "tag": body.get("tag_name").cloned().unwrap_or_default(),
        "url": body.get("html_url").cloned().unwrap_or_default(),
        "published_at": body.get("published_at").cloned().unwrap_or_default(),
        "assets": body.get("assets").cloned().unwrap_or_default(),
        "current_version": env!("CARGO_PKG_VERSION"),
    });
    *state
        .update_cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((std::time::Instant::now(), out.clone()));
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_match_extensions() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            content_type("assets/app.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("assets/app.css"), "text/css; charset=utf-8");
        assert_eq!(content_type("logo.svg"), "image/svg+xml");
        assert_eq!(content_type("logo.png"), "image/png");
        assert_eq!(content_type("favicon.ico"), "image/x-icon");
        assert_eq!(content_type("manifest.json"), "application/json");
        assert_eq!(content_type("font.woff2"), "font/woff2");
        assert_eq!(content_type("mystery.bin"), "application/octet-stream");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
