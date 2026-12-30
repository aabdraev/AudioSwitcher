//! Запуск вместе с Windows через раздел реестра `Run` текущего пользователя.

use std::ffi::c_void;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows_core::{HSTRING, Result};

pub struct Autostart {
    run: &'static str,
    /// Здесь диспетчер задач отмечает записи, которые пользователь отключил.
    approved: &'static str,
    command: String,
}

impl Autostart {
    /// Автозапуск этой самой программы.
    pub fn current() -> Result<Self> {
        let exe = std::env::current_exe()?;
        Ok(Self {
            run: r"Software\Microsoft\Windows\CurrentVersion\Run",
            approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            command: format!("\"{}\"", exe.display()),
        })
    }

    const NAME: &str = "AudioSwitcher";

    /// Включён, только если запись указывает на эту программу и не отключена в диспетчере задач.
    pub fn enabled(&self) -> bool {
        let Some(data) = read(self.run, Self::NAME, RRF_RT_REG_SZ.0) else {
            return false;
        };
        let text: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|&c| c != 0)
            .collect();
        // Нечётный первый байт означает «отключено».
        let disabled = read(self.approved, Self::NAME, RRF_RT_REG_BINARY.0)
            .is_some_and(|state| state.first().is_some_and(|b| b & 1 == 1));
        String::from_utf16_lossy(&text).eq_ignore_ascii_case(&self.command) && !disabled
    }

    pub fn set(&self, enabled: bool) -> Result<()> {
        // Отметка об отключении не должна пережить новое решение пользователя.
        delete(self.approved, Self::NAME)?;
        if !enabled {
            return delete(self.run, Self::NAME);
        }
        let command = HSTRING::from(&self.command);
        // Размер в байтах вместе с завершающим нулём.
        let size = (command.len() + 1) * size_of::<u16>();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.run),
                &HSTRING::from(Self::NAME),
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                size as u32,
            )
            .ok()
        }
    }
}

fn read(key: &str, name: &str, kind: u32) -> Option<Vec<u8>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut buffer = vec![0u8; 2048];
    let mut size = buffer.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            windows::Win32::System::Registry::REG_ROUTINE_FLAGS(kind),
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut size),
        )
    };
    status.is_ok().then(|| {
        buffer.truncate(size as usize);
        buffer
    })
}

/// Отсутствие значения не считается ошибкой.
fn delete(key: &str, name: &str) -> Result<()> {
    let status =
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
    if status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        status.ok()
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::RegDeleteTreeW;

    use super::*;

    /// Работает в своём временном разделе, настоящий автозапуск не трогает.
    #[test]
    fn turns_on_and_off_and_respects_task_manager() {
        let autostart = Autostart {
            run: r"Software\AudioSwitcher.Test\Run",
            approved: r"Software\AudioSwitcher.Test\Approved",
            command: r#""C:\Test folder\audio-switcher.exe""#.to_string(),
        };
        autostart.set(false).unwrap();
        assert!(!autostart.enabled());
        autostart.set(true).unwrap();
        assert!(autostart.enabled());

        let disabled = [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(autostart.approved),
                &HSTRING::from(Autostart::NAME),
                windows::Win32::System::Registry::REG_BINARY.0,
                Some(disabled.as_ptr().cast()),
                disabled.len() as u32,
            )
            .ok()
            .unwrap();
        }
        assert!(!autostart.enabled());
        autostart.set(true).unwrap();
        assert!(autostart.enabled());

        autostart.set(false).unwrap();
        assert!(!autostart.enabled());
        unsafe {
            RegDeleteTreeW(
                HKEY_CURRENT_USER,
                windows_core::w!(r"Software\AudioSwitcher.Test"),
            )
            .ok()
            .unwrap();
        }
    }
}
