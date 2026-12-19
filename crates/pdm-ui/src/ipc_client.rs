//! Async IPC bridge: request worker + UI message inbox + HTTP helpers.

use pdm_ipc::proto::*;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

// ---------- IPC async bridge ----------

pub(crate) enum UiMsg {
    Statuses(Vec<FileStatusDto>),
    DaemonStatus(DaemonStatusDto),
    LockResult(LockBatchResult),
    UnlockResult(UnlockBatchResult),
    SyncSummary(SyncSummaryDto),
    Versions(Vec<VersionEntryDto>),
    OpResult(OperationResult),
    DeletionRequest {
        path: String,
        result: Result<(String, bool), String>,
    },
    /// Wizard: auth succeeded; carries the long-lived device token.
    Authed {
        token: String,
    },
    /// Wizard: vault list fetched from server (id, name).
    Vaults(Vec<(String, String)>),
    /// Wizard: new vault created server-side.
    VaultCreated {
        id: String,
        name: String,
    },
    /// Update check response from /api/v1/update/latest.
    UpdateCheck(serde_json::Value),
    /// Update package downloaded to a temp file.
    UpdateFile {
        path: PathBuf,
        tag: String,
    },
    /// Update check/download error — routed to update dialog state.
    UpdateError(String),
    Error(String),
}

// ---------- server HTTP helpers (blocking, run on worker threads) ----------

/// Format a non-success HTTP response for the wizard/status line, preferring
/// the server's JSON `message`/`error` field and falling back to a generic
/// message when the body is missing or not an object.
pub(crate) fn api_error_message(status: u16, body: &serde_json::Value) -> String {
    let msg = body
        .get("message")
        .or_else(|| body.get("error"))
        .and_then(|m| m.as_str())
        .unwrap_or("request failed");
    format!("HTTP {status}: {msg}")
}

pub(crate) fn api_json(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = match method {
        "GET" => client.get(url),
        "POST" => client.post(url),
        "DELETE" => client.delete(url),
        _ => return Err("bad method".into()),
    };
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().map_err(|e| format!("network: {e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| format!("read body: {e}"))?;
    // Parse best-effort so non-JSON error bodies still surface the HTTP status.
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if !status.is_success() {
        if v.is_null() && !text.trim().is_empty() {
            return Err(format!("HTTP {}: {}", status.as_u16(), text.trim()));
        }
        return Err(api_error_message(status.as_u16(), &v));
    }
    if v.is_null() {
        let preview: String = text.trim().chars().take(80).collect();
        return Err(format!("bad json response: {preview}"));
    }
    Ok(v)
}

/// Run blocking HTTP work on a thread; result arrives via the UI inbox.
pub(crate) fn spawn_http(tx: Sender<UiMsg>, f: impl FnOnce() -> UiMsg + Send + 'static) {
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
}

pub(crate) struct Ipc {
    tx: Sender<Request>,
}

impl Ipc {
    pub(crate) fn spawn() -> (Self, Receiver<UiMsg>, Sender<UiMsg>) {
        let (req_tx, req_rx) = channel::<Request>();
        let (msg_tx, msg_rx) = channel::<UiMsg>();
        let worker_tx = msg_tx.clone();
        std::thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let msg_tx = worker_tx.clone();
                std::thread::spawn(move || {
                    let msg = match pdm_ipc::request(&req) {
                        Ok(resp) => match resp {
                            Response::FileStatuses(v) => UiMsg::Statuses(v),
                            Response::DaemonStatus(s) => UiMsg::DaemonStatus(s),
                            Response::LockBatch(b) => UiMsg::LockResult(b),
                            Response::UnlockBatch(b) => UiMsg::UnlockResult(b),
                            Response::SyncSummary(s) => UiMsg::SyncSummary(s),
                            Response::VersionHistory(v) => UiMsg::Versions(v),
                            Response::OperationResult(r) => UiMsg::OpResult(r),
                            Response::Ack => UiMsg::OpResult(OperationResult::ok("done")),
                        },
                        Err(e) => UiMsg::Error(e.to_string()),
                    };
                    let _ = msg_tx.send(msg);
                });
            }
        });
        (Self { tx: req_tx }, msg_rx, msg_tx)
    }

    pub(crate) fn call(&self, req: Request) {
        let _ = self.tx.send(req);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_message_prefers_message_then_error_then_fallback() {
        assert_eq!(
            api_error_message(400, &serde_json::json!({"message": "invalid input"})),
            "HTTP 400: invalid input"
        );
        assert_eq!(
            api_error_message(404, &serde_json::json!({"error": "not found"})),
            "HTTP 404: not found"
        );
        assert_eq!(
            api_error_message(502, &serde_json::Value::Null),
            "HTTP 502: request failed"
        );
        assert_eq!(
            api_error_message(500, &serde_json::json!({"message": 7})),
            "HTTP 500: request failed"
        );
    }
}
