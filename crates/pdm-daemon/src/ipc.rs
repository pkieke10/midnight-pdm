//! IPC server: accepts interprocess local-socket connections on a dedicated
//! thread and dispatches requests into the tokio runtime via Handle::block_on.

use pdm_ipc::proto::Request;
use pdm_ipc::transport;
use std::io::{Read, Write};
use std::sync::Arc;

use crate::core::Daemon;

/// Frame helpers are private in pdm-ipc; re-implement the tiny wire format here.
fn write_frame(w: &mut impl Write, payload: &[u8]) -> std::io::Result<()> {
    w.write_all(&(payload.len() as u32).to_le_bytes())?;
    w.write_all(payload)?;
    w.flush()
}

fn read_frame(r: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf);
    if len > 64 * 1024 * 1024 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Spawn the IPC accept loop on a background thread.
/// `handle` is used to run async daemon methods from this sync thread.
pub fn spawn_ipc_server(daemon: Arc<Daemon>, handle: tokio::runtime::Handle) {
    std::thread::spawn(move || {
        let listener = match transport::bind() {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("ipc bind failed on {}: {e}", transport::socket_display());
                return;
            }
        };
        tracing::info!(socket = %transport::socket_display(), "ipc server listening");
        use interprocess::local_socket::traits::ListenerExt;
        for conn in listener.incoming() {
            match conn {
                Ok(mut stream) => {
                    let daemon = daemon.clone();
                    let handle = handle.clone();
                    std::thread::spawn(move || {
                        loop {
                            let frame = match read_frame(&mut stream) {
                                Ok(f) => f,
                                Err(_) => break,
                            };
                            let req: Request = match serde_json::from_slice(&frame) {
                                Ok(r) => r,
                                Err(e) => {
                                    tracing::warn!("bad ipc request: {e}");
                                    break;
                                }
                            };
                            let is_shutdown = matches!(req, Request::Shutdown);
                            let resp = handle.block_on(async { daemon.handle_request(&req).await });
                            let payload = match serde_json::to_vec(&resp) {
                                Ok(p) => p,
                                Err(e) => {
                                    tracing::warn!("ipc response serialize failed: {e}");
                                    break;
                                }
                            };
                            if write_frame(&mut stream, &payload).is_err() {
                                break;
                            }
                            if is_shutdown {
                                tracing::info!("shutdown requested via ipc");
                                std::process::exit(0);
                            }
                        }
                    });
                }
                Err(e) => tracing::warn!("ipc accept error: {e}"),
            }
        }
    });
}
