//! Скрытое главное окно: иконка в трее, её меню и цикл сообщений.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use audio_switcher::audio::{Audio, Com, Direction, Watcher};
use audio_switcher::lang::Lang;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW, GetWindowThreadProcessId,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WM_SETTINGCHANGE, WM_USER, WNDCLASSW, WS_POPUP,
};
use windows_core::{HSTRING, Owned, PCWSTR, Result, w};

use crate::autostart::Autostart;
use crate::icon::{self, SpeakerIcon};
use crate::{popup, show_error};

const CLASS: PCWSTR = w!("AudioSwitcher.Tray");
const ICON_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW: u32 = WM_APP + 2;
/// Изменились громкость, mute или основное устройство.
const WM_AUDIO: u32 = WM_APP + 3;
/// Выбор иконки с клавиатуры (`NINF_KEY | NIN_SELECT`).
const NIN_KEYSELECT: u32 = WM_USER + 1;

/// Explorer рассылает это сообщение после перезапуска: иконку нужно добавить заново.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

thread_local! {
    static WATCHER: RefCell<Option<Watcher>> = const { RefCell::new(None) };
    /// Значок, который сейчас должен быть в трее.
    static ICON: Cell<SpeakerIcon> = const { Cell::new(SpeakerIcon::Muted) };
}

pub fn run() -> Result<()> {
    unsafe {
        let _mutex = Owned::new(CreateMutexW(
            None,
            false,
            w!("Local\\AudioSwitcher.Instance"),
        )?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return show_running_instance();
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let _com = Com::init()?;
        TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));

        let instance = GetModuleHandleW(None)?.into();
        popup::register(instance)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows_core::Error::from_thread());
        }
        // Обычное скрытое окно, а не message-only: иначе не придут широковещательные сообщения.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("AudioSwitcher"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        // HWND нельзя передать в другой поток напрямую, поэтому только его значение.
        let target = hwnd.0 as isize;
        let watcher = Watcher::new(move || {
            let hwnd = HWND(target as *mut _);
            let _ = PostMessageW(Some(hwnd), WM_AUDIO, WPARAM(0), LPARAM(0));
        })?;
        WATCHER.set(Some(watcher));
        update_icon();
        add_icon(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        popup::destroy();
        // Отписаться нужно до освобождения COM.
        drop(WATCHER.take());
        Ok(())
    }
}

/// Повторный запуск просто открывает окно уже работающей копии.
fn show_running_instance() -> Result<()> {
    unsafe {
        let hwnd = FindWindowW(CLASS, None)?;
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        PostMessageW(Some(hwnd), WM_SHOW, WPARAM(0), LPARAM(0))
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => match lparam.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => report(popup::toggle(icon_rect(hwnd))),
            WM_CONTEXTMENU => {
                let point = POINT {
                    x: i32::from(wparam.0 as i16),
                    y: i32::from((wparam.0 >> 16) as i16),
                };
                report(show_menu(hwnd, point));
            }
            _ => {}
        },
        WM_SHOW => report(popup::open(icon_rect(hwnd))),
        WM_AUDIO => {
            if update_icon() {
                notify(hwnd, NIM_MODIFY);
            }
        }
        WM_SETTINGCHANGE => notify(hwnd, NIM_MODIFY),
        WM_CLOSE => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        WM_DESTROY => {
            notify(hwnd, NIM_DELETE);
            unsafe { PostQuitMessage(0) };
        }
        _ if Some(&msg) == TASKBAR_CREATED.get() => add_icon(hwnd),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn report(result: Result<()>) {
    if let Err(e) = result {
        show_error(&e);
    }
}

/// Перечитывает состояние звука. Возвращает `true`, если значок нужно перерисовать.
fn update_icon() -> bool {
    let state = WATCHER.with_borrow_mut(|w| w.as_mut().and_then(Watcher::output_state));
    let icon = SpeakerIcon::from_state(state);
    ICON.replace(icon) != icon
}

/// Если Explorer ещё не запущен, добавить иконку не выйдет, но позже придёт `TaskbarCreated`.
fn add_icon(hwnd: HWND) {
    notify(hwnd, NIM_ADD);
    notify(hwnd, NIM_SETVERSION);
}

fn notify(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
    let icon = icon::tray_icon(size, ICON.get()).ok();
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    if let Some(icon) = &icon {
        data.uFlags |= NIF_ICON;
        data.hIcon = **icon;
    }
    for (to, from) in data.szTip.iter_mut().zip("AudioSwitcher".encode_utf16()) {
        *to = from;
    }
    let _ = unsafe { Shell_NotifyIconW(action, &data) };
}

fn icon_rect(hwnd: HWND) -> Option<RECT> {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconGetRect(&id).ok() }
}

fn show_menu(hwnd: HWND, point: POINT) -> Result<()> {
    let audio = Audio::new()?;
    let devices = audio.all_devices()?;
    let lang = Lang::current();
    let text = lang.text();
    let autostart = Autostart::current()?;
    let autostart_on = autostart.enabled();
    // Номера команд: устройства с единицы, затем выход, автозапуск и языки.
    let exit = devices.len() + 1;
    let toggle_autostart = exit + 1;
    let first_lang = toggle_autostart + 1;
    let command = unsafe {
        let menu = Owned::new(CreatePopupMenu()?);
        for direction in [Direction::Output, Direction::Input] {
            let title = HSTRING::from(text.direction(direction));
            AppendMenuW(*menu, MF_STRING | MF_GRAYED, 0, &title)?;
            for (i, device) in devices.iter().enumerate() {
                if device.direction == direction {
                    let checked = if device.is_default {
                        MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    // Одиночный & в меню означает подчёркивание следующей буквы.
                    let name = HSTRING::from(device.name.replace('&', "&&"));
                    AppendMenuW(*menu, MF_STRING | checked, i + 1, &name)?;
                }
            }
            AppendMenuW(*menu, MF_SEPARATOR, 0, None)?;
        }
        let checked = if autostart_on { MF_CHECKED } else { MF_STRING };
        let title = HSTRING::from(text.autostart);
        AppendMenuW(*menu, MF_STRING | checked, toggle_autostart, &title)?;
        let languages = Owned::new(CreatePopupMenu()?);
        for (i, item) in Lang::ALL.into_iter().enumerate() {
            let checked = if item == lang { MF_CHECKED } else { MF_STRING };
            let name = HSTRING::from(item.name());
            AppendMenuW(*languages, MF_STRING | checked, first_lang + i, &name)?;
        }
        let title = HSTRING::from(text.language);
        AppendMenuW(*menu, MF_POPUP, (*languages).0 as usize, &title)?;
        // Теперь подменю удалит само меню.
        std::mem::forget(languages);
        AppendMenuW(*menu, MF_STRING, exit, &HSTRING::from(text.exit))?;

        // Без этого меню не закроется по щелчку мимо него.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let command = TrackPopupMenu(*menu, flags, point.x, point.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        command.0 as usize
    };
    if command == exit {
        unsafe { DestroyWindow(hwnd)? };
    } else if command == toggle_autostart {
        autostart.set(!autostart_on)?;
    } else if let Some(lang) = command
        .checked_sub(first_lang)
        .and_then(|i| Lang::ALL.get(i))
    {
        lang.save()?;
    } else if let Some(device) = command.checked_sub(1).and_then(|i| devices.get(i)) {
        audio.set_default(device)?;
    }
    Ok(())
}
