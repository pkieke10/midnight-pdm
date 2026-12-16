//! Midnight PDM local IPC protocol (spec §6.4).
//!
//! Length-prefixed JSON messages over:
//! - Linux: Unix domain socket `$XDG_RUNTIME_DIR/pdm-daemon.sock` (0600)
//! - Windows: Named pipe `\\.\pipe\pdm-daemon-<user>` (user-restricted DACL)

pub mod proto;
pub mod transport;

pub use proto::*;
pub use transport::{bind, call, connect, request, serve_responder, socket_display, socket_name};
#[cfg(unix)]
pub use transport::socket_path;
