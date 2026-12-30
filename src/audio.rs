//! Работа с аудиоустройствами Windows через Core Audio API.

use std::sync::Arc;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows_core::{GUID, HRESULT, HSTRING, IUnknown, PCWSTR, Result, implement, interface};

/// Инициализирует COM на текущем потоке и освобождает его при уничтожении.
/// Должен жить дольше всех остальных объектов этого модуля.
pub struct Com;

impl Com {
    pub fn init() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Output,
    Input,
}

impl Direction {
    fn flow(self) -> EDataFlow {
        match self {
            Self::Output => eRender,
            Self::Input => eCapture,
        }
    }
}

pub struct Device {
    pub id: String,
    pub name: String,
    pub direction: Direction,
    pub is_default: bool,
    raw: IMMDevice,
}

impl Device {
    /// Открывает управление громкостью этого устройства.
    pub fn volume(&self) -> Result<Volume> {
        let raw = unsafe { self.raw.Activate(CLSCTX_ALL, None)? };
        Ok(Volume(raw))
    }
}

pub struct Volume(IAudioEndpointVolume);

impl Volume {
    /// Громкость от 0.0 до 1.0, как на системном ползунке.
    pub fn level(&self) -> Result<f32> {
        unsafe { self.0.GetMasterVolumeLevelScalar() }
    }

    pub fn set_level(&self, level: f32) -> Result<()> {
        unsafe {
            self.0
                .SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
        }
    }

    pub fn muted(&self) -> Result<bool> {
        unsafe { Ok(self.0.GetMute()?.as_bool()) }
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        unsafe { self.0.SetMute(muted, std::ptr::null()) }
    }
}

pub struct Audio {
    enumerator: IMMDeviceEnumerator,
}

impl Audio {
    pub fn new() -> Result<Self> {
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Self { enumerator })
    }

    /// Активные (подключённые и включённые) устройства.
    pub fn devices(&self, direction: Direction) -> Result<Vec<Device>> {
        let default = self.default_id(direction, eConsole)?;
        unsafe {
            let items = self
                .enumerator
                .EnumAudioEndpoints(direction.flow(), DEVICE_STATE_ACTIVE)?;
            (0..items.GetCount()?)
                .map(|i| {
                    let raw = items.Item(i)?;
                    let id = device_id(&raw)?;
                    let name = raw
                        .OpenPropertyStore(STGM_READ)?
                        .GetValue(&PKEY_Device_FriendlyName)?
                        .to_string();
                    let is_default = default.as_ref() == Some(&id);
                    Ok(Device {
                        id,
                        name,
                        direction,
                        is_default,
                        raw,
                    })
                })
                .collect()
        }
    }

    /// Сначала устройства вывода, затем ввода.
    pub fn all_devices(&self) -> Result<Vec<Device>> {
        let mut devices = self.devices(Direction::Output)?;
        devices.extend(self.devices(Direction::Input)?);
        Ok(devices)
    }

    /// `None`, если устройств этого типа нет.
    fn default_id(&self, direction: Direction, role: ERole) -> Result<Option<String>> {
        match unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(direction.flow(), role)
        } {
            Ok(device) => device_id(&device).map(Some),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Делает устройство основным для всех ролей, включая звонки.
    pub fn set_default(&self, device: &Device) -> Result<()> {
        for role in [eConsole, eMultimedia, eCommunications] {
            set_default_for_role(&device.id, role)?;
        }
        Ok(())
    }
}

type Callback = Arc<dyn Fn() + Send + Sync>;

/// Следит за устройством вывода по умолчанию и его громкостью.
///
/// Обработчик вызывается из системного потока, и обращаться из него к аудиоустройствам
/// нельзя: нужно только передать сигнал своему потоку, а тот вызовет `output_state`.
pub struct Watcher {
    audio: Audio,
    devices: IMMNotificationClient,
    events: IAudioEndpointVolumeCallback,
    /// Устройство, на изменения громкости которого мы подписаны.
    current: Option<(String, Volume)>,
}

impl Watcher {
    pub fn new(on_change: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let on_change: Callback = Arc::new(on_change);
        let audio = Audio::new()?;
        let devices: IMMNotificationClient = DeviceEvents(on_change.clone()).into();
        let events: IAudioEndpointVolumeCallback = VolumeEvents(on_change).into();
        unsafe {
            audio
                .enumerator
                .RegisterEndpointNotificationCallback(&devices)?
        };
        Ok(Self {
            audio,
            devices,
            events,
            current: None,
        })
    }

    /// Громкость и mute основного устройства вывода, `None`, если его нет.
    /// Если основное устройство сменилось, подписывается на новое.
    pub fn output_state(&mut self) -> Option<(f32, bool)> {
        let id = self.audio.default_id(Direction::Output, eConsole).ok()?;
        if id.as_ref() != self.current.as_ref().map(|(id, _)| id) {
            self.unsubscribe();
            self.current = id.and_then(|id| self.subscribe(id).ok());
        }
        let (_, volume) = self.current.as_ref()?;
        Some((volume.level().ok()?, volume.muted().ok()?))
    }

    fn subscribe(&self, id: String) -> Result<(String, Volume)> {
        let wide = HSTRING::from(&id);
        unsafe {
            let device = self.audio.enumerator.GetDevice(PCWSTR(wide.as_ptr()))?;
            let volume = Volume(device.Activate(CLSCTX_ALL, None)?);
            volume.0.RegisterControlChangeNotify(&self.events)?;
            Ok((id, volume))
        }
    }

    fn unsubscribe(&mut self) {
        if let Some((_, volume)) = self.current.take() {
            // Устройство уже могли отключить, тогда и отписываться не от чего.
            let _ = unsafe { volume.0.UnregisterControlChangeNotify(&self.events) };
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.unsubscribe();
        let _ = unsafe {
            self.audio
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.devices)
        };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeEvents(Callback);

impl IAudioEndpointVolumeCallback_Impl for VolumeEvents_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        (self.0)();
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceEvents(Callback);

impl IMMNotificationClient_Impl for DeviceEvents_Impl {
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        (self.0)();
        Ok(())
    }

    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = String::from_utf16_lossy(raw.as_wide());
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        Ok(id)
    }
}

fn set_default_for_role(id: &str, role: ERole) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok()
    }
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Недокументированный интерфейс Windows: публичного API для смены устройства
/// по умолчанию нет. Методы до `set_default_endpoint` не вызываются и нужны только
/// для правильного порядка в таблице, поэтому их аргументы не описаны.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn get_mix_format(&self) -> HRESULT;
    unsafe fn get_device_format(&self) -> HRESULT;
    unsafe fn reset_device_format(&self) -> HRESULT;
    unsafe fn set_device_format(&self) -> HRESULT;
    unsafe fn get_processing_period(&self) -> HRESULT;
    unsafe fn set_processing_period(&self) -> HRESULT;
    unsafe fn get_share_mode(&self) -> HRESULT;
    unsafe fn set_share_mode(&self) -> HRESULT;
    unsafe fn get_property_value(&self) -> HRESULT;
    unsafe fn set_property_value(&self) -> HRESULT;
    unsafe fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

/// Тесты работают с настоящими устройствами, но записывают только те значения,
/// которые уже установлены, поэтому настройки звука не меняются.
#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTIONS: [Direction; 2] = [Direction::Output, Direction::Input];

    #[test]
    fn lists_devices_with_names_and_one_default() {
        let _com = Com::init().unwrap();
        let audio = Audio::new().unwrap();
        for direction in DIRECTIONS {
            let devices = audio.devices(direction).unwrap();
            assert!(
                devices
                    .iter()
                    .all(|d| !d.name.is_empty() && !d.id.is_empty())
            );
            let defaults = devices.iter().filter(|d| d.is_default).count();
            assert_eq!(defaults, usize::from(!devices.is_empty()));
        }
    }

    #[test]
    fn writes_back_current_volume_and_mute() {
        let _com = Com::init().unwrap();
        let audio = Audio::new().unwrap();
        for direction in DIRECTIONS {
            for device in audio.devices(direction).unwrap() {
                let volume = device.volume().unwrap();
                let (level, muted) = (volume.level().unwrap(), volume.muted().unwrap());
                volume.set_level(level).unwrap();
                volume.set_muted(muted).unwrap();
                assert!((volume.level().unwrap() - level).abs() < 0.01);
                assert_eq!(volume.muted().unwrap(), muted);
            }
        }
    }

    /// Записывает уже установленную громкость: Windows всё равно присылает уведомление.
    #[test]
    fn watcher_reports_state_and_volume_events() {
        let _com = Com::init().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut watcher = Watcher::new(move || {
            let _ = sender.send(());
        })
        .unwrap();
        let Some((level, _)) = watcher.output_state() else {
            return; // Нет устройств вывода.
        };
        let (_, volume) = watcher.current.as_ref().unwrap();
        volume.set_level(level).unwrap();
        receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("нет уведомления о громкости");
    }

    #[test]
    fn sets_current_default_again() {
        let _com = Com::init().unwrap();
        let audio = Audio::new().unwrap();
        for direction in DIRECTIONS {
            for role in [eConsole, eMultimedia, eCommunications] {
                if let Some(id) = audio.default_id(direction, role).unwrap() {
                    set_default_for_role(&id, role).unwrap();
                    assert_eq!(audio.default_id(direction, role).unwrap(), Some(id));
                }
            }
        }
    }
}
