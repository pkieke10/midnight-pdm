//! Framed JSON transport over interprocess local sockets.
//!
//! Wire format: u32 LE length prefix + UTF-8 JSON payload.
//!
//! Naming:
//! - Linux/Unix: filesystem socket `$XDG_RUNTIME_DIR/pdm-daemon-<user>.sock`
//!   (fallback `/tmp/...`), created mode 0600 by the daemon.
//! - Windows: namespaced name `pdm-daemon-<user>` -> `\\.\pipe\pdm-daemon-<user>`.

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ConnectOptions, ListenerOptions, Name, Stream};
use std::io::{Read, Write};
use std::path::PathBuf;

use crate::proto::{IpcError, Request, Response};

const MAX_FRAME: u32 = 64 * 1024 * 1024; // 64 MiB guard

fn username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".into())
}

/// Filesystem path of the unix socket (None on Windows).
#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    let base = std::env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp"));
    base.join(format!("pdm-daemon-{}.sock", username()))
}

/// Build the platform-appropriate local socket `Name`.
#[cfg(unix)]
pub fn socket_name() -> Name<'static> {
    use interprocess::local_socket::ToFsName;
    use interprocess::os::unix::local_socket::FilesystemUdSocket;
    socket_path()
        .to_fs_name::<FilesystemUdSocket>()
        .expect("valid socket path")
        .into_owned()
}

#[cfg(windows)]
pub fn socket_name() -> Name<'static> {
    use interprocess::local_socket::ToNsName;
    // GenericNamespaced maps to \\.\pipe\<name> on Windows.
    format!("pdm-daemon-{}", username())
        .to_ns_name::<interprocess::local_socket::GenericNamespaced>()
        .expect("valid pipe name")
        .into_owned()
}

/// Human-readable socket identifier for logs/errors.
pub fn socket_display() -> String {
    #[cfg(unix)]
    {
        socket_path().display().to_string()
    }
    #[cfg(windows)]
    {
        format!("\\\\.\\pipe\\pdm-daemon-{}", username())
    }
}

/// Connect to a running daemon. Fails with [`IpcError::NotRunning`] if absent.
pub fn connect() -> Result<Stream, IpcError> {
    let name = socket_name();
    ConnectOptions::new()
        .name(name)
        .connect_sync()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound
                || e.kind() == std::io::ErrorKind::ConnectionRefused
            {
                IpcError::NotRunning
            } else {
                IpcError::Io(e)
            }
        })
}

fn write_frame(w: &mut impl Write, payload: &[u8]) -> std::io::Result<()> {
    w.write_all(&(payload.len() as u32).to_le_bytes())?;
    w.write_all(payload)?;
    w.flush()
}

fn read_frame(r: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf);
    if len > MAX_FRAME {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Send one request and read one response on an already-connected stream.
pub fn call(stream: &mut Stream, req: &Request) -> Result<Response, IpcError> {
    let payload = serde_json::to_vec(req)?;
    write_frame(stream, &payload)?;
    let resp_bytes = read_frame(stream)?;
    Ok(serde_json::from_slice(&resp_bytes)?)
}

/// One-shot request: connect, send, receive, disconnect.
pub fn request(req: &Request) -> Result<Response, IpcError> {
    let mut s = connect()?;
    call(&mut s, req)
}

/// Serve a listener, invoking `handler` for each request. Each connection is
/// handled on its own thread; a connection may carry multiple sequential
/// request/response pairs until the peer disconnects.
pub fn serve_responder<F>(
    listener: interprocess::local_socket::Listener,
    handler: F,
) -> std::io::Result<()>
where
    F: Fn(&Request) -> Response + Send + Sync + 'static,
{
    let handler = std::sync::Arc::new(handler);
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let h = handler.clone();
                std::thread::spawn(move || {
                    let mut stream = stream;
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
                        let shutdown = matches!(req, Request::Shutdown);
                        let resp = h(&req);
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
                        if shutdown {
                            break;
                        }
                    }
                });
            }
            Err(e) => {
                tracing::warn!("ipc accept error: {e}");
            }
        }
    }
    Ok(())
}

/// Create a listener bound to the daemon socket.
/// On unix a stale socket file is removed first; the daemon must chmod 0600.
pub fn bind() -> Result<interprocess::local_socket::Listener, IpcError> {
    let name = socket_name();
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(socket_path());
    }
    let listener = ListenerOptions::new().name(name).create_sync()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(socket_path(), std::fs::Permissions::from_mode(0o600));
    }
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::*;

    #[test]
    fn frame_roundtrip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"hello").unwrap();
        let mut cursor = std::io::Cursor::new(buf);
        assert_eq!(read_frame(&mut cursor).unwrap(), b"hello");
    }

    #[test]
    fn end_to_end_over_socket() {
        let listener = bind().unwrap();
        let path = socket_path();
        std::thread::spawn(move || {
            serve_responder(listener, |req| match req {
                Request::GetDaemonStatus => Response::DaemonStatus(DaemonStatusDto {
                    running: true,
                    vault_path: Some("/tmp/v".into()),
                    server_url: None,
                    username: None,
                    device_id: None,
                    pending_actions: 0,
                }),
                _ => Response::Ack,
            })
            .unwrap();
        });
        // wait for socket file
        for _ in 0..50 {
            if path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let resp = request(&Request::GetDaemonStatus).unwrap();
        assert!(matches!(resp, Response::DaemonStatus(s) if s.running));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn proto_serde() {
        let req = Request::LockFiles {
            paths: vec!["a/b.sldprt".into()],
            ttl_secs: Some(60),
        };
        let j = serde_json::to_string(&req).unwrap();
        let back: Request = serde_json::from_slice(j.as_bytes()).unwrap();
        assert!(matches!(back, Request::LockFiles { .. }));
        let resp = Response::SyncSummary(SyncSummaryDto::default());
        let _ = serde_json::to_string(&resp).unwrap();
    }
}
