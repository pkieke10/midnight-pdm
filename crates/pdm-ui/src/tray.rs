//! Windows system tray (icon + menu on a background thread).

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
};

/// Keeps the tray icon alive and services its events on a dedicated
/// thread — the Slint/winit event loop stops processing messages while the window is
/// hidden, so tray clicks must not depend on it.
pub struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    pub fn new(hwnd: Arc<AtomicIsize>) -> Option<Self> {
        let png = include_bytes!("../../../assets/midnight-pdm-64.png");
        let img = image::load_from_memory(png).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let icon = Icon::from_rgba(img.into_raw(), w, h).ok()?;

        let menu = Menu::new();
        let open = MenuItem::with_id("open", "Open Midnight PDM", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let _ = menu.append(&open);
        let _ = menu.append(&quit);

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Midnight PDM")
            .with_icon(icon)
            .build()
            .ok()?;

        // Event loop on its own thread (winit stops processing while the
        // window is hidden, so tray events can't wait for update()).
        let hwnd2 = hwnd.clone();
        std::thread::spawn(move || loop {
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == "open" {
                    show_window(&hwnd2);
                } else if ev.id == "quit" {
                    std::process::exit(0);
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if matches!(
                    ev,
                    TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. }
                ) {
                    show_window(&hwnd2);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        });

        Some(Self { _icon: icon })
    }
}

/// Restore + focus the main window from its HWND (works while hidden,
/// which is when the tray is the only way back in).
fn show_window(hwnd: &AtomicIsize) {
    let h = hwnd.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    unsafe {
        let w: HWND = h as *mut core::ffi::c_void;
        if IsIconic(w) != 0 {
            ShowWindow(w, SW_RESTORE);
        } else {
            ShowWindow(w, SW_SHOW);
        }
        SetForegroundWindow(w);
    }
}
