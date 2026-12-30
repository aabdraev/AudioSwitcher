//! Цвета, шрифты и значки. Значки берутся из системного шрифта Windows.

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLEARTYPE_QUALITY, CreateFontIndirectW, DEFAULT_CHARSET, DRAW_TEXT_FORMAT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DrawTextW, FONT_QUALITY, HDC, HFONT, LOGFONTW,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_core::{Owned, PCWSTR, w};

pub const GLYPH_SPEAKER: &str = "\u{E767}";
pub const GLYPH_SPEAKER_OFF: &str = "\u{E74F}";
pub const GLYPH_MIC: &str = "\u{E720}";
pub const GLYPH_MIC_OFF: &str = "\u{EC54}";
pub const GLYPH_EQUALIZER: &str = "\u{E9E9}";
pub const GLYPH_BACK: &str = "\u{E72B}";
pub const GLYPH_THUMB: &str = "\u{EA3B}";

const TEXT_FACE: &str = "Segoe UI";
const GLYPH_FACE: &str = "Segoe MDL2 Assets";

pub struct Theme {
    pub background: COLORREF,
    /// Тонкая рамка окна.
    pub border: COLORREF,
    pub hover: COLORREF,
    /// Фон основного устройства.
    pub active: COLORREF,
    pub text: COLORREF,
    pub secondary: COLORREF,
    pub track: COLORREF,
    pub accent: COLORREF,
}

impl Theme {
    pub fn current() -> Self {
        if uses_light(w!("AppsUseLightTheme")) {
            Self {
                background: rgb(0xF9F9F9),
                border: rgb(0xC8C8C8),
                hover: rgb(0xEFEFEF),
                active: rgb(0xDCEAF7),
                text: rgb(0x1A1A1A),
                secondary: rgb(0x5D5D5D),
                track: rgb(0x8A8A8A),
                accent: rgb(0x005FB8),
            }
        } else {
            Self {
                background: rgb(0x2C2C2C),
                border: rgb(0x4A4A4A),
                hover: rgb(0x363636),
                active: rgb(0x30414C),
                text: rgb(0xFFFFFF),
                secondary: rgb(0xC8C8C8),
                track: rgb(0x9A9A9A),
                accent: rgb(0x60CDFF),
            }
        }
    }
}

/// `COLORREF` хранит байты в порядке BGR.
fn rgb(hex: u32) -> COLORREF {
    COLORREF((hex & 0xFF) << 16 | hex & 0xFF00 | hex >> 16)
}

/// Промежуточный цвет: при `t = 0` это `from`, при `t = 1` это `to`.
pub fn mix(from: COLORREF, to: COLORREF, t: f32) -> COLORREF {
    let channel = |shift: u32| {
        let (a, b) = (
            (from.0 >> shift & 0xFF) as f32,
            (to.0 >> shift & 0xFF) as f32,
        );
        ((a + (b - a) * t).round() as u32) << shift
    };
    COLORREF(channel(0) | channel(8) | channel(16))
}

pub fn uses_light(value: PCWSTR) -> bool {
    let mut data = 1u32;
    let mut size = size_of::<u32>() as u32;
    // Если значения нет, остаётся светлая тема, как и в самой Windows.
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast::<c_void>()),
            Some(&mut size),
        )
    };
    data != 0
}

pub fn text_font(height: i32, weight: i32) -> Owned<HFONT> {
    font(TEXT_FACE, height, weight, CLEARTYPE_QUALITY)
}

pub fn glyph_font(height: i32) -> Owned<HFONT> {
    font(GLYPH_FACE, height, 400, ANTIALIASED_QUALITY)
}

fn font(face: &str, height: i32, weight: i32, quality: FONT_QUALITY) -> Owned<HFONT> {
    let mut desc = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: quality,
        ..Default::default()
    };
    for (to, from) in desc.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *to = from;
    }
    unsafe { Owned::new(CreateFontIndirectW(&desc)) }
}

pub fn draw_text(
    dc: HDC,
    font: &Owned<HFONT>,
    color: COLORREF,
    mut rect: RECT,
    text: &str,
    format: DRAW_TEXT_FORMAT,
) {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let previous = SelectObject(dc, (**font).into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        let format = format | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        DrawTextW(dc, &mut text, &mut rect, format);
        SelectObject(dc, previous);
    }
}
