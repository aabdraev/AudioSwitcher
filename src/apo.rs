//! Настройки эквалайзера для Equalizer APO. Звук обрабатывает она, здесь только
//! пишется свой файл настроек и подключается к общему `config.txt`.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt::Write;
use std::fs;
use std::io;
use std::path::PathBuf;

use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegGetValueW, RegOpenKeyExW,
};
use windows_core::{HSTRING, Owned, w};

/// Частоты полос в герцах.
pub const BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
/// Наибольшее усиление и ослабление полосы в децибелах.
pub const LIMIT: i8 = 12;

const FILE: &str = "AudioSwitcher.txt";
const CONFIG: &str = "config.txt";
const BACKUP: &str = "config.txt.before-audioswitcher";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Setting {
    pub enabled: bool,
    pub gains: [i8; 10],
}

pub struct Apo {
    dir: PathBuf,
    /// Настройки по GUID устройства.
    settings: BTreeMap<String, Setting>,
}

/// Стоит ли Equalizer APO на этом устройстве.
pub fn installed_on(device_id: &str) -> bool {
    let path = HSTRING::from(format!(
        r"SOFTWARE\EqualizerAPO\Child APOs\{}",
        guid(device_id)
    ));
    let mut key = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &path, None, KEY_READ, &mut key) };
    if status.is_err() {
        return false;
    }
    // Закрывает раздел.
    drop(unsafe { Owned::new(key) });
    true
}

/// Идентификатор Core Audio имеет вид `{0.0.0.00000000}.{guid}`.
fn guid(device_id: &str) -> &str {
    device_id.rsplit('.').next().unwrap_or(device_id)
}

fn config_dir() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\EqualizerAPO"),
            w!("ConfigPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
}

impl Apo {
    /// `None`, если Equalizer APO не установлена.
    pub fn open() -> Option<Self> {
        config_dir().map(Self::at)
    }

    fn at(dir: PathBuf) -> Self {
        let text = fs::read_to_string(dir.join(FILE)).unwrap_or_default();
        Self {
            dir,
            settings: parse(&text),
        }
    }

    pub fn setting(&self, device_id: &str) -> Setting {
        self.settings
            .get(guid(device_id))
            .copied()
            .unwrap_or_default()
    }

    /// Запоминает настройку и записывает файл: Equalizer APO применяет его сразу.
    pub fn set(&mut self, device_id: &str, setting: Setting) -> io::Result<()> {
        if self.setting(device_id) == setting {
            return Ok(());
        }
        self.settings.insert(guid(device_id).to_string(), setting);
        // Временный файл, чтобы Equalizer APO не прочитала половину настроек.
        let temporary = self.dir.join("AudioSwitcher.tmp");
        fs::write(&temporary, render(&self.settings))?;
        fs::rename(&temporary, self.dir.join(FILE))?;
        self.include()
    }

    /// Дописывает подключение своего файла в конец `config.txt`, остальное не меняет.
    fn include(&self) -> io::Result<()> {
        let path = self.dir.join(CONFIG);
        let mut config = fs::read(&path)?;
        let line = format!("Include: {FILE}");
        let included = String::from_utf8_lossy(&config)
            .lines()
            .any(|l| l.trim().eq_ignore_ascii_case(&line));
        if included {
            return Ok(());
        }
        let backup = self.dir.join(BACKUP);
        if !backup.exists() {
            fs::write(backup, &config)?;
        }
        if !config.is_empty() && !config.ends_with(b"\n") {
            config.extend_from_slice(b"\r\n");
        }
        config.extend_from_slice(format!("{line}\r\n").as_bytes());
        fs::write(path, config)
    }
}

/// Строки `# device` хранят настройки, остальное выполняет Equalizer APO.
fn render(settings: &BTreeMap<String, Setting>) -> String {
    let mut text = String::from("# Created by AudioSwitcher. Manual changes are overwritten.\r\n");
    for (guid, setting) in settings {
        let state = if setting.enabled { "on" } else { "off" };
        let gains = setting.gains.map(|g| g.to_string()).join(" ");
        let _ = write!(text, "\r\n# device {guid} {state} {gains}\r\n");
        if !setting.enabled || setting.gains == [0; 10] {
            continue;
        }
        // Общее ослабление на величину самого большого подъёма не даёт звуку хрипеть.
        let preamp = -i32::from(setting.gains.into_iter().max().unwrap_or(0).max(0));
        let curve: Vec<String> = BANDS
            .iter()
            .zip(setting.gains)
            .map(|(band, gain)| format!("{band} {gain}"))
            .collect();
        let _ = write!(
            text,
            "Device: {guid}\r\nChannel: all\r\nPreamp: {preamp} dB\r\nGraphicEQ: {}\r\n",
            curve.join("; ")
        );
    }
    text.push_str("\r\nDevice: all\r\n");
    text
}

fn parse(text: &str) -> BTreeMap<String, Setting> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.strip_prefix("# device ")?.split_whitespace();
            let guid = words.next()?.to_string();
            let enabled = words.next()? == "on";
            let mut gains = [0; 10];
            for gain in &mut gains {
                *gain = words.next()?.parse::<i8>().ok()?.clamp(-LIMIT, LIMIT);
            }
            Some((guid, Setting { enabled, gains }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}";

    /// Работает во временной папке, настоящие настройки Equalizer APO не трогает.
    #[test]
    fn saves_settings_and_includes_file_once() {
        let dir = std::env::temp_dir().join(format!("audioswitcher-apo-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(CONFIG), "Preamp: -4 dB").unwrap();

        let mut setting = Setting {
            enabled: true,
            gains: [6, 0, 0, 0, 0, 0, 0, 0, 0, -3],
        };
        let mut apo = Apo::at(dir.clone());
        apo.set(DEVICE, setting).unwrap();
        let file = fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(file.contains("Device: {11111111-2222-3333-4444-555555555555}"));
        assert!(file.contains("Preamp: -6 dB"));
        assert!(file.contains("31 6; 62 0;"));
        assert_eq!(Apo::at(dir.clone()).setting(DEVICE), setting);

        setting.enabled = false;
        apo.set(DEVICE, setting).unwrap();
        let file = fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!file.contains("GraphicEQ"));
        assert_eq!(Apo::at(dir.clone()).setting(DEVICE), setting);

        let config = fs::read_to_string(dir.join(CONFIG)).unwrap();
        assert_eq!(config, "Preamp: -4 dB\r\nInclude: AudioSwitcher.txt\r\n");
        assert_eq!(
            fs::read_to_string(dir.join(BACKUP)).unwrap(),
            "Preamp: -4 dB"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
