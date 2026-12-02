//! The tray icon and its menu (Windows): the pairing code, what's going on, a new code, starting
//! with Windows, quitting.

use std::time::{Duration, Instant};

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

use crate::{Shared, load_config, save_config, status_line};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Pulse Bridge";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn starts_with_windows() -> bool {
    let (key, name) = (wide(RUN_KEY), wide(RUN_NAME));
    // SAFETY: valid NUL-terminated strings; no data buffer is asked for, only whether the value exists
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == 0
    }
}

fn set_start_with_windows(on: bool) {
    let (key, name) = (wide(RUN_KEY), wide(RUN_NAME));
    let exe = std::env::current_exe().map(|p| format!("\"{}\"", p.display())).unwrap_or_default();
    let data = wide(&exe);
    // SAFETY: valid NUL-terminated strings; the data length is the buffer's size in bytes
    unsafe {
        if on {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        }
    }
}

fn icon() -> Option<Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png")).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

pub fn run(state: Shared) {
    let code_text = |c: &str| format!("Pairing code: {} {}", &c[..3.min(c.len())], &c[3.min(c.len())..]);
    let title = MenuItem::new("Pulse Bridge", false, None);
    let code = MenuItem::new(code_text(&state.lock().unwrap().code), false, None);
    let status = MenuItem::new(status_line(&state.lock().unwrap()), false, None);
    let new_code = MenuItem::new("New pairing code", true, None);
    let autostart = CheckMenuItem::new("Start with Windows", true, starts_with_windows(), None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &title,
        &code,
        &status,
        &PredefinedMenuItem::separator(),
        &new_code,
        &autostart,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Pulse Bridge");
    if let Some(i) = icon() {
        builder = builder.with_icon(i);
    }
    let Ok(tray) = builder.build() else { return };
    // the first start: start with Windows from now on (it can be switched off in the menu)
    if !crate::config_path().with_file_name("started").exists() {
        set_start_with_windows(true);
        autostart.set_checked(true);
        let _ = std::fs::write(crate::config_path().with_file_name("started"), b"1");
    }

    let mut last_status = String::new();
    let mut tick = Instant::now();
    loop {
        // the tray's window messages
        // SAFETY: a zeroed MSG is a valid out-parameter; standard message pump
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == quit.id() {
                return;
            } else if ev.id == new_code.id() {
                let mut cfg = load_config();
                cfg.code = pulse_core::presence::new_code();
                save_config(&cfg);
                state.lock().unwrap().code = cfg.code.clone();
                code.set_text(code_text(&cfg.code));
            } else if ev.id == autostart.id() {
                set_start_with_windows(autostart.is_checked());
            }
        }
        if tick.elapsed() > Duration::from_secs(1) {
            tick = Instant::now();
            let line = status_line(&state.lock().unwrap());
            if line != last_status {
                status.set_text(&line);
                let _ = tray.set_tooltip(Some(format!("Pulse Bridge\n{line}").chars().take(120).collect::<String>()));
                last_status = line;
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
