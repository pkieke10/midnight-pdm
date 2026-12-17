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
    Error(String),
}

// ---------- server HTTP helpers (blocking, run on worker threads) ----------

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
    let v: serde_json::Value = resp.json().map_err(|e| format!("bad json: {e}"))?;
    if !status.is_success() {
        let msg = v
            .get("message")
            .or_else(|| v.get("error"))
            .and_then(|m| m.as_str())
            .unwrap_or("request failed")
            .to_string();
        return Err(format!("HTTP {}: {}", status.as_u16(), msg));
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
