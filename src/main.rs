#![windows_subsystem = "windows"]

mod apo;
mod autostart;
mod icon;
mod popup;
mod theme;
mod tray;

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows_core::{HSTRING, w};

fn main() {
    if let Err(e) = tray::run() {
        show_error(&e);
    }
}

fn show_error(error: &windows_core::Error) {
    let text = HSTRING::from(error.to_string());
    unsafe { MessageBoxW(None, &text, w!("AudioSwitcher"), MB_OK | MB_ICONERROR) };
}
