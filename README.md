# AudioSwitcher

A small Windows tray utility to switch audio devices and control their volume.
Written in Rust on plain Win32, with no GUI framework. The executable is about 200 KB.

<img src="docs/screenshot.png" alt="AudioSwitcher popup with output and input devices" width="360">

*Device names in the screenshot are examples.*

## Features

- Switch the default output and input device in one click, including the device used for calls.
- Volume and mute for every active device.
- Popup that slides out from the taskbar and follows the Windows light or dark theme.
- Tray icon that shows the output volume level and mute state.
- Optional start with Windows.
- Per-device 10-band equalizer (requires [Equalizer APO](https://sourceforge.net/projects/equalizerapo/)).
- English and Russian interface.
- A command line tool for scripts.

## Usage

Run `audio-switcher.exe`. It lives in the notification area; running it again opens the popup.

| Action | Result |
|---|---|
| Left click the tray icon | Open the popup |
| Right click the tray icon | Quick device switching, start with Windows, language, exit |
| Click a device name | Make it the default |
| Click the speaker or microphone icon | Mute or unmute |
| Drag a slider or use the mouse wheel | Change the volume |

Keyboard in the popup: `↑` `↓` select a device, `←` `→` change its volume, `M` mutes,
`Enter` or `Space` makes it the default, `Esc` closes.

### Command line

```
audio-switcher-cli list                       list devices
audio-switcher-cli volume <number> <0-100>    set volume
audio-switcher-cli mute <number> <on|off>     mute or unmute
audio-switcher-cli default <number>           make the device default
```

## Equalizer

Install Equalizer APO, select your devices in its Configurator and restart Windows. Devices
with it get an equalizer button (or press `E` in the popup). AudioSwitcher writes its settings to
`AudioSwitcher.txt` in the Equalizer APO config folder and adds one `Include` line to
`config.txt`, keeping a copy of the original. Filters already in `config.txt` still apply.

<img src="docs/equalizer.png" alt="Equalizer view with ten bands and presets" width="360">

## Building

You need Windows, [Rust](https://rustup.rs) and the Visual Studio Build Tools with the
"Desktop development with C++" workload.

```
cargo build --release
```

The executables appear in `target\release`.

The tests use the real audio devices of the machine. They only write back values that are
already set, so your sound settings stay as they are.

```
cargo test
```

## Notes

- Built and tested on Windows 11.
- Windows has no public API for changing the default device, so AudioSwitcher uses the
  undocumented `IPolicyConfig` interface, as similar tools do. A Windows update could break it.
- The selected language is stored in `HKEY_CURRENT_USER\Software\AudioSwitcher`.

## License

[MIT](LICENSE). The tray icon is based on Fluent UI System Icons,
see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
