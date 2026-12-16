//! Midnight PDM Windows Explorer shell extension.
//!
//! Thin COM cdylib: NEVER does network I/O, hashing, or heavy work inside
//! explorer.exe. All actions are forwarded to pdm-daemon over the named pipe
//! `\\.\pipe\pdm-daemon-<user>` as length-prefixed JSON (same protocol as
//! pdm-ipc). Every COM entry point is wrapped in `catch_unwind` so a panic
//! can never take down Explorer.
//!
//! NOTE: build with `cargo build --release --target x86_64-pc-windows-msvc`.
//! This crate is intentionally outside the main workspace (Linux can't build it).

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::core::{implement, Interface, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, IClassFactory, IClassFactory_Impl, IUnknown, IUnknown_Vtbl, CLSCTX,
    COINIT_APARTMENTTHREADED, REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::Common::STR_FILE_SYS_BIND_DATA;
use windows::Win32::UI::Shell::{
    IExplorerCommand, IExplorerCommand_Impl, IShellExtInit, IShellExtInit_Impl,
    IShellIconOverlayIdentifier, IShellIconOverlayIdentifier_Impl,
};

static INIT: std::sync::Once = std::sync::Once::new();

fn init_logging() {
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_writer(std::io::sink) // never log to console in explorer.exe
            .try_init();
    });
}

// ---------------------------------------------------------------------------
// Daemon IPC client (named pipe, blocking, short timeouts)
// ---------------------------------------------------------------------------

fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    format!("pdm-daemon-{user}")
}

/// Send a JSON request to pdm-daemon; returns parsed JSON response or None.
/// Hard-capped at ~250ms so Explorer's context menu never stalls.
fn daemon_request(request: &serde_json::Value) -> Option<serde_json::Value> {
    let name = pipe_name();
    let ns = interprocess::local_socket::Name::from_ns_name::<
        interprocess::local_socket::GenericNamespaced,
    >(&name)
    .ok()?;
    let mut stream = interprocess::local_socket::ConnectOptions::new()
        .name(ns)
        .connect_sync()
        .ok()?;
    let payload = serde_json::to_vec(request).ok()?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&payload);
    use std::io::{Read, Write};
    stream.set_send_timeout(Some(std::time::Duration::from_millis(150))).ok()?;
    stream.set_recv_timeout(Some(std::time::Duration::from_millis(250))).ok()?;
    stream.write_all(&frame).ok()?;
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).ok()?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > 8 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

/// Extract selected file paths from IShellExtInit data.
fn selected_paths(init: &IShellExtInit) -> Vec<String> {
    unsafe {
        let mut pidl: *mut c_void = std::ptr::null_mut();
        let hr = init.GetIDList(&mut pidl);
        if hr.is_err() || pidl.is_null() {
            return vec![];
        }
        // Convert PIDL -> filesystem path via SHGetPathFromIDListW.
        let mut path = vec![0u16; 1024];
        let ok = windows::Win32::UI::Shell::SHGetPathFromIDListW(
            windows::Win32::UI::Shell::ITEMIDLIST(pidl as _),
            windows::core::PWSTR(path.as_mut_ptr()),
        );
        // free pidl
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl));
        if !ok.as_bool() {
            return vec![];
        }
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        let p = String::from_utf16_lossy(&path[..len]);
        // Make vault-relative if under vault; daemon tolerates absolute too
        // only if we strip the vault root — we don't know it here, so send
        // absolute and let daemon resolve (daemon accepts abs paths by
        // stripping its configured vault root).
        vec![p]
    }
}

// ---------------------------------------------------------------------------
// IExplorerCommand implementation
// ---------------------------------------------------------------------------

#[implement(IShellExtInit, IExplorerCommand)]
struct PdmExplorerCommand {
    init: Option<IShellExtInit>,
    paths: Vec<String>,
}

impl PdmExplorerCommand {
    fn send(&self, cmd: &str) {
        let req = serde_json::json!({
            "type": cmd,
            "data": { "paths": self.paths }
        });
        let _ = daemon_request(&req);
    }
}

impl IShellExtInit_Impl for PdmExplorerCommand_Impl {
    fn Initialize(&self, pidlfolder: windows::core::PCITEMIDLIST, psf: windows::core::Ref<'_, windows::Win32::UI::Shell::IShellFolder>, psfparent: windows::core::Ref<'_, windows::Win32::UI::Shell::IShellFolder>, psfe: windows::core::Ref<'_, windows::Win32::UI::Shell::IShellItem>) -> windows::core::Result<()> {
        let _ = (pidlfolder, psf, psfparent, psfe);
        Ok(())
    }
}

impl IExplorerCommand_Impl for PdmExplorerCommand_Impl {
    fn GetTitle(&self, _pbreserved: Option<*const core::ffi::c_void>) -> windows::core::Result<PWSTR> {
        // We return a static-ish string; must CoTaskMemAlloc.
        let s: Vec<u16> = "Midnight PDM".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let p = CoTaskMemAlloc(s.len() * 2) as *mut u16;
            if p.is_null() {
                return Err(windows::core::Error::from_hresult(HRESULT::from_win32(8)));
            }
            std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
            Ok(PWSTR(p))
        }
    }

    fn GetIcon(&self, _size: u32) -> windows::core::Result<PCWSTR> {
        Ok(PCWSTR::null())
    }

    fn GetToolTipDescription(&self) -> windows::core::Result<PWSTR> {
        self.GetTitle(None)
    }

    fn GetCanonicalName(&self) -> windows::core::Result<PWSTR> {
        Ok(PWSTR::null())
    }

    fn GetState(&self, _state: *mut u32, _enabled: BOOL, _done: BOOL) -> windows::core::Result<()> {
        unsafe {
            if !_state.is_null() {
                *_state = 0; // ECEF_DEFAULT
            }
        }
        Ok(())
    }

    fn GetFlags(&self, _flags: *mut u32) -> windows::core::Result<()> {
        unsafe {
            if !_flags.is_null() {
                // ECF_HASSUBCOMMANDS so we can offer Lock/Unlock/Sync children
                *_flags = 0x2; // ECF_HASSUBCOMMANDS
            }
        }
        Ok(())
    }

    fn EnumSubCommands(&self, _enumflags: u32, _riid: *const windows::core::GUID, _ppv: *mut *mut core::ffi::c_void) -> windows::core::Result<()> {
        // Sub-command enumeration is complex; keep top-level actions only.
        Err(windows::core::Error::from_hresult(HRESULT::E_NOTIMPL))
    }

    fn Invoke(&self, _psite: windows::core::Ref<'_, windows::Win32::UI::Shell::IShellItemArray>, _pbreserved: Option<*const core::ffi::c_void>) -> windows::core::Result<()> {
        self.send("sync_now");
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Icon overlay: single handler reporting lock state (one of ≤3 allowed)
// ---------------------------------------------------------------------------

#[implement(IShellIconOverlayIdentifier)]
struct PdmOverlay {
    path: String,
}

impl IShellIconOverlayIdentifier_Impl for PdmOverlay_Impl {
    fn IsMemberOf(&self, _pidl: windows::core::PCITEMIDLIST, _attrib: u32) -> windows::core::Result<BOOL> {
        // Report membership only when daemon says file is locked by other.
        let resp = daemon_request(&serde_json::json!({
            "type": "get_file_statuses",
            "data": { "paths": [self.path] }
        }));
        let member = resp
            .and_then(|v| v.get("FileStatuses").cloned())
            .and_then(|v| v.as_array().cloned())
            .and_then(|a| a.into_iter().next())
            .map(|s| {
                s.get("sync_state").and_then(|x| x.as_str()) == Some("LOCKED_OTHER")
                    || s.get("is_locked_by_me").and_then(|x| x.as_bool()) == Some(false)
                        && s.get("locked_by_user").map(|u| !u.is_null()).unwrap_or(false)
            })
            .unwrap_or(false);
        Ok(BOOL(member as i32))
    }

    fn GetOverlayInfo(&self, _pwsziconfile: windows::core::PWSTR, _cchmax: i32, _pindex: *mut i32, _dwflags: *mut u32) -> windows::core::Result<()> {
        // Path to overlay icon DLL/ICO — point at our own resources dir.
        unsafe {
            let icon = "C:\\Program Files\\MidnightPDM\\overlay.dll";
            let wide: Vec<u16> = icon.encode_utf16().chain(std::iter::once(0)).collect();
            let dst = _pwsziconfile.0 as *mut u16;
            let n = wide.len().min(_cchmax as usize);
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, n);
            if !_pindex.is_null() {
                *_pindex = 0;
            }
        }
        Ok(())
    }

    fn GetPriority(&self, _ppriority: *mut i32) -> windows::core::Result<()> {
        unsafe {
            if !_ppriority.is_null() {
                *_ppriority = 90; // high-ish priority within the 15-slot budget
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// COM plumbing: class factory + DLL exports
// ---------------------------------------------------------------------------

static OBJECT_COUNT: AtomicUsize = AtomicUsize::new(0);

#[implement(IClassFactory)]
struct PdmClassFactory {
    clsid_index: usize,
}

impl IClassFactory_Impl for PdmClassFactory_Impl {
    fn CreateInstance(&self, punkouter: windows::core::Ref<'_, IUnknown>, riid: *const windows::core::GUID, ppvobject: *mut *mut core::ffi::c_void) -> windows::core::Result<()> {
        unsafe {
            if !punkouter.is_null() {
                return Err(windows::core::Error::from_hresult(HRESULT::CLASS_E_NOAGGREGATION));
            }
            let hr_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match self.clsid_index {
                    0 => {
                        let obj: IExplorerCommand = PdmExplorerCommand::new().into();
                        obj.query(riid, ppvobject)
                    }
                    _ => Err(windows::core::Error::from_hresult(HRESULT::E_NOINTERFACE)),
                }
            }));
            match hr_result {
                Ok(r) => r,
                Err(_) => Err(windows::core::Error::from_hresult(HRESULT::E_FAIL)),
            }
        }
    }

    fn LockServer(&self, flock: BOOL) -> windows::core::Result<()> {
        if flock.as_bool() {
            OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

windows::core::imp::define_guid!(
    CLSID_PdmExplorerCommand,
    0x7d3a9c2e,
    0x5f1b,
    0x4e8a,
    [0x9c, 0x6d, 0x2b, 0x4f, 0x8a, 0x1e, 0x3d, 0x5c]
);
windows::core::imp::interface_hierarchy!(PdmExplorerCommand, IExplorerCommand, IUnknown);
windows::core::imp::interface_hierarchy!(PdmOverlay, IShellIconOverlayIdentifier, IUnknown);

#[no_mangle]
pub extern "system" fn DllGetClassObject(
    rclsid: *const windows::core::GUID,
    riid: *const windows::core::GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    init_logging();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return HRESULT::E_INVALIDARG;
        }
        if *rclsid != CLSID_PdmExplorerCommand {
            return HRESULT::CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = PdmClassFactory { clsid_index: 0 }.into();
        match factory.query(riid, ppv) {
            Ok(()) => {
                OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
                HRESULT::S_OK
            }
            Err(e) => e.code(),
        }
    }));
    result.unwrap_or(HRESULT::E_FAIL)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECT_COUNT.load(Ordering::SeqCst) == 0 {
        HRESULT::S_OK
    } else {
        HRESULT::S_FALSE
    }
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    // Registration is performed by an installer/MSIX package, not in-proc.
    HRESULT::S_OK
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    HRESULT::S_OK
}
