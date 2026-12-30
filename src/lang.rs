//! Язык интерфейса. По умолчанию английский, выбор хранится в реестре пользователя.

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows_core::{HSTRING, PCWSTR, Result, w};

use crate::audio::Direction;

const KEY: PCWSTR = w!(r"Software\AudioSwitcher");
const VALUE: PCWSTR = w!("Language");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    English,
    Russian,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::English, Self::Russian];

    /// Сохранённый язык, а если его нет или он неизвестен, то английский.
    pub fn current() -> Self {
        let mut buffer = [0u16; 16];
        let mut size = size_of_val(&buffer) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                KEY,
                VALUE,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status.is_err() {
            return Self::English;
        }
        let code = String::from_utf16_lossy(&buffer);
        Self::from_code(code.trim_end_matches('\0'))
    }

    pub fn save(self) -> Result<()> {
        let code = HSTRING::from(self.code());
        // Размер в байтах вместе с завершающим нулём.
        let size = (code.len() + 1) * size_of::<u16>();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                KEY,
                VALUE,
                REG_SZ.0,
                Some(code.as_ptr().cast()),
                size as u32,
            )
            .ok()
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Russian => "ru",
        }
    }

    fn from_code(code: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|lang| lang.code() == code)
            .unwrap_or(Self::English)
    }

    /// Название языка на нём самом.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Russian => "Русский",
        }
    }

    pub fn text(self) -> &'static Text {
        match self {
            Self::English => &ENGLISH,
            Self::Russian => &RUSSIAN,
        }
    }
}

pub struct Text {
    pub output: &'static str,
    pub input: &'static str,
    pub no_devices: &'static str,
    pub language: &'static str,
    pub autostart: &'static str,
    pub equalizer: &'static str,
    pub flat: &'static str,
    pub bass: &'static str,
    pub voice: &'static str,
    pub treble: &'static str,
    pub steps: &'static str,
    pub exit: &'static str,
    pub muted: &'static str,
    pub bad_volume: &'static str,
    pub bad_device: &'static str,
    pub usage: &'static str,
}

impl Text {
    pub fn direction(&self, direction: Direction) -> &'static str {
        match direction {
            Direction::Output => self.output,
            Direction::Input => self.input,
        }
    }
}

static ENGLISH: Text = Text {
    output: "Output",
    input: "Input",
    no_devices: "No audio devices found",
    language: "Language",
    autostart: "Start with Windows",
    equalizer: "Equalizer",
    flat: "Flat",
    bass: "Bass",
    voice: "Voice",
    treble: "Treble",
    steps: "Steps",
    exit: "Exit",
    muted: "muted",
    bad_volume: "Volume must be from 0 to 100",
    bad_device: "No device with this number, see list",
    usage: "\
Usage:
  audio-switcher-cli list                       list devices
  audio-switcher-cli volume <number> <0-100>    set volume
  audio-switcher-cli mute <number> <on|off>     mute or unmute
  audio-switcher-cli default <number>           make the device default",
};

static RUSSIAN: Text = Text {
    output: "Вывод",
    input: "Ввод",
    no_devices: "Аудиоустройства не найдены",
    language: "Язык",
    autostart: "Запускать вместе с Windows",
    equalizer: "Эквалайзер",
    flat: "Ровно",
    bass: "Бас",
    voice: "Голос",
    treble: "Верхи",
    steps: "Шаги",
    exit: "Выход",
    muted: "без звука",
    bad_volume: "Громкость: от 0 до 100",
    bad_device: "Нет устройства с таким номером, см. list",
    usage: "\
Использование:
  audio-switcher-cli list                       список устройств
  audio-switcher-cli volume <номер> <0-100>     громкость
  audio-switcher-cli mute <номер> <on|off>      отключить или включить звук
  audio-switcher-cli default <номер>            сделать устройство основным",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Записывает уже выбранный язык, поэтому настройку не меняет.
    #[test]
    fn saves_current_language_again() {
        let lang = Lang::current();
        lang.save().unwrap();
        assert_eq!(Lang::current(), lang);
    }

    #[test]
    fn codes_round_trip_and_unknown_is_english() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), lang);
        }
        for code in ["", "de", "RU"] {
            assert_eq!(Lang::from_code(code), Lang::English);
        }
    }
}
