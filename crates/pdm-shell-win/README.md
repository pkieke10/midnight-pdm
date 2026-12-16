# pdm-shell-win — Windows Explorer shell extension

Thin COM `cdylib` for Windows Explorer integration (IExplorerCommand context
menu + IShellIconOverlayIdentifier). **Status: scaffold — requires a Windows
toolchain (`x86_64-pc-windows-msvc`) to compile and has NOT been verified.**

Design rules enforced here (per architecture spec §8.1):

- No network I/O, hashing, or heavy work inside `explorer.exe` — every action
  is forwarded to `pdm-daemon` over `\\.\pipe\pdm-daemon-<user>` as
  length-prefixed JSON (identical wire format to `pdm-ipc`).
- Every COM entry point is wrapped in `catch_unwind`; a panic returns `E_FAIL`
  and can never crash Explorer.
- Status queries use ~150–250ms timeouts with graceful fallback.
- At most one overlay handler is registered (Windows caps overlays at ~15
  system-wide); extend `PdmOverlay` rather than adding handlers.

## Build

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
```

Produces `pdm_shell_win.dll`. Register via an installer/MSIX sparse package
that writes the COM registrations for `CLSID_PdmExplorerCommand` (see
`windows::core::imp::define_guid!` in `src/lib.rs`). Sign the DLL with an
internal/enterprise cert to avoid SmartScreen friction.

## Context menu actions

`Invoke` currently maps the top-level command to `sync_now`. Extend
`PdmExplorerCommand` (sub-command enumeration via `EnumSubCommands`) to add
`Lock`, `Unlock`, `Sync Now`, `Open History` entries sending the matching IPC
requests — the daemon already implements all of them.
