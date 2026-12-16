//! IPC server: accepts interprocess local-socket connections on a dedicated
//! thread and dispatches requests into the tokio runtime via Handle::block_on.
//!
//! A watchdog re-binds the socket if the filesystem entry disappears (e.g. a
//! transient second daemon instance removed it during startup), so clients
//! never see a permanently "daemon is not running" state.

use pdm_ipc::proto::Request;
use pdm_ipc::transport;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Accept loop for one bound listener. Runs until the listener errors out.
fn serve(listener: interprocess::local_socket::Listener, daemon: Arc<Daemon>, handle: tokio::runtime::Handle) {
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
            Err(e) => {
                tracing::warn!("ipc accept error: {e}");
                break;
            }
        }
    }
}

/// Bind the socket and spawn its accept thread.
fn bind_and_serve(daemon: Arc<Daemon>, handle: tokio::runtime::Handle) -> bool {
    match transport::bind() {
        Ok(listener) => {
            tracing::info!(socket = %transport::socket_display(), "ipc server listening");
            std::thread::spawn(move || serve(listener, daemon, handle));
            true
        }
        Err(e) => {
            tracing::error!("ipc bind failed on {}: {e}", transport::socket_display());
            false
        }
    }
}

/// Spawn the IPC accept loop on a background thread, plus a watchdog that
/// re-binds if the socket file is removed while we keep running.
pub fn spawn_ipc_server(daemon: Arc<Daemon>, handle: tokio::runtime::Handle) {
    if !bind_and_serve(daemon.clone(), handle.clone()) {
        return;
    }

    // Watchdog (unix only): if the socket path vanishes, re-bind so clients
    // can connect. Named pipes on Windows can't be unlinked this way.
    #[cfg(unix)]
    {
        let rebound = Arc::new(AtomicBool::new(false));
        let daemon_w = daemon.clone();
        let handle_w = handle.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let path = transport::socket_path();
            if !path.exists() && !rebound.swap(true, Ordering::SeqCst) {
                tracing::warn!("ipc socket missing; re-binding");
                bind_and_serve(daemon_w.clone(), handle_w.clone());
                rebound.store(false, Ordering::SeqCst);
            }
        });
    }
    #[cfg(not(unix))]
    let _ = (daemon, handle);
}
