//! Значок в трее: наушники с полосками уровня громкости.
//!
//! Контуры взяты из значка «Headphones Sound Wave» набора Fluent UI System Icons
//! (Microsoft, лицензия MIT, см. THIRD-PARTY-NOTICES.md).

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPath, CloseFigure, CreateBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, EndPath, FillPath, FillRect,
    GdiFlush, HBITMAP, HBRUSH, HDC, LineTo, MoveToEx, PolyBezierTo, SelectObject, SetPolyFillMode,
    WINDING,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use windows_core::{Error, Owned, Result, w};

use crate::theme::uses_light;

/// Дуга оголовья и чашки с вырезами.
const HEADPHONES: &str = "M3.5 12C3.5 7.30558 7.30558 3.5 12 3.5C16.6944 3.5 20.5 7.30558 20.5 12V14H18.25C17.8358 14 17.5 14.3358 17.5 14.75V21.25C17.5 21.6642 17.8358 22 18.25 22H19C20.6569 22 22 20.6569 22 19V12C22 6.47715 17.5228 2 12 2C6.47715 2 2 6.47715 2 12V19C2 20.6569 3.34315 22 5 22H5.75C6.16421 22 6.5 21.6642 6.5 21.25V14.75C6.5 14.3358 6.16421 14 5.75 14H3.5V12ZM20.5 15.5V19C20.5 19.8284 19.8284 20.5 19 20.5V15.5H20.5ZM3.5 19V15.5H5V20.5C4.17157 20.5 3.5 19.8284 3.5 19Z";

/// Полоски слева направо: середина по горизонтали, верх и низ. Они уже пары пикселей,
/// поэтому рисуются не контуром, а прямоугольниками по пиксельной сетке, иначе расплываются.
const BARS: [(f32, f32, f32); 3] = [(8.75, 14.0, 20.0), (12.0, 11.0, 23.0), (15.25, 14.0, 20.0)];
/// Толщина полоски.
const BAR_WIDTH: f32 = 1.5;

/// Крестик на месте полосок, когда звук отключён.
const CROSS: [&str; 2] = [
    "M8.5 14.5L9.5 13.5L15.5 19.5L14.5 20.5Z",
    "M14.5 13.5L15.5 14.5L9.5 20.5L8.5 19.5Z",
];

/// Левый верхний угол и сторона квадрата, в который вписан рисунок.
const ORIGIN: (f32, f32) = (1.5, 2.0);
const SPAN: f32 = 21.0;
/// Во сколько раз крупнее рисуется значок перед уменьшением, ради сглаживания.
const SCALE: i32 = 8;
/// Яркость негорящих полосок.
const FAINT: u8 = 0x60;

/// Что показывает значок в трее.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeakerIcon {
    Muted,
    /// Число горящих полосок.
    Bars(usize),
}

impl SpeakerIcon {
    /// Пороги как у системного значка. `None` означает, что устройства вывода нет.
    pub fn from_state(state: Option<(f32, bool)>) -> Self {
        match state {
            None | Some((_, true)) => Self::Muted,
            Some((level, false)) => Self::Bars(match (level * 100.0).round() as u32 {
                0 => 0,
                1..=33 => 1,
                34..=66 => 2,
                _ => 3,
            }),
        }
    }
}

/// Рисует значок для трея в цвет панели задач.
pub fn tray_icon(size: i32, speaker: SpeakerIcon) -> Result<Owned<HICON>> {
    let color: u32 = if uses_light(w!("SystemUsesLightTheme")) {
        0x1A
    } else {
        0xFF
    };
    let mask = coverage(size, speaker)?;
    unsafe {
        let (bitmap, pixels) = dib(size)?;
        for (pixel, alpha) in pixels.iter_mut().zip(mask) {
            *pixel = u32::from(alpha) << 24 | color << 16 | color << 8 | color;
        }
        let empty = Owned::new(CreateBitmap(size, size, 1, 1, None));
        let icon = ICONINFO {
            fIcon: true.into(),
            hbmMask: *empty,
            hbmColor: *bitmap,
            ..Default::default()
        };
        Ok(Owned::new(CreateIconIndirect(&icon)?))
    }
}

/// Непрозрачность каждого пикселя значка.
fn coverage(size: i32, speaker: SpeakerIcon) -> Result<Vec<u8>> {
    let big = size * SCALE;
    let scale = big as f32 / SPAN;
    unsafe {
        let (bitmap, pixels) = dib(big)?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(Error::from_thread());
        }
        let previous = SelectObject(dc, (*bitmap).into());
        SetPolyFillMode(dc, WINDING);
        fill(dc, HEADPHONES, scale, 0xFF);
        match speaker {
            SpeakerIcon::Muted => {
                for line in CROSS {
                    fill(dc, line, scale, 0xFF);
                }
            }
            SpeakerIcon::Bars(lit) => {
                for i in 0..BARS.len() {
                    fill_bar(dc, size, i, if i < lit { 0xFF } else { FAINT });
                }
            }
        }
        SelectObject(dc, previous);
        let _ = DeleteDC(dc);
        let _ = GdiFlush();

        // Рисунок серый, поэтому яркость пикселя и есть его непрозрачность.
        let (big, step) = (big as usize, SCALE as usize);
        let mut mask = Vec::with_capacity((size * size) as usize);
        for y in (0..big).step_by(step) {
            for x in (0..big).step_by(step) {
                let sum: u32 = (y..y + step)
                    .flat_map(|row| &pixels[row * big + x..row * big + x + step])
                    .map(|pixel| pixel & 0xFF)
                    .sum();
                mask.push((sum / (step * step) as u32) as u8);
            }
        }
        Ok(mask)
    }
}

/// Границы полоски в пикселях значка. Рисунок симметричен относительно середины.
fn bar_rect(size: i32, index: usize) -> RECT {
    let scale = size as f32 / SPAN;
    let (x, top, bottom) = BARS[index];
    let mut width = (BAR_WIDTH * scale).round().max(1.0) as i32;
    // Средняя полоска ровно посередине, только если её чётность совпадает с чётностью значка.
    if index == 1 && width % 2 != size % 2 {
        width += 1;
    }
    let offset = (x - BARS[1].0).abs() * scale;
    let side = ((size as f32 / 2.0 - offset - width as f32 / 2.0).round()) as i32;
    let left = if index == 2 {
        size - side - width
    } else {
        side
    };
    RECT {
        left,
        top: ((top - ORIGIN.1) * scale).round() as i32,
        right: left + width,
        bottom: ((bottom - ORIGIN.1) * scale).round() as i32,
    }
}

unsafe fn fill_bar(dc: HDC, size: i32, index: usize, gray: u8) {
    let r = bar_rect(size, index);
    let big = RECT {
        left: r.left * SCALE,
        top: r.top * SCALE,
        right: r.right * SCALE,
        bottom: r.bottom * SCALE,
    };
    unsafe {
        let brush = gray_brush(gray);
        FillRect(dc, &big, *brush);
    }
}

fn gray_brush(gray: u8) -> Owned<HBRUSH> {
    let gray = u32::from(gray);
    unsafe { Owned::new(CreateSolidBrush(COLORREF(gray << 16 | gray << 8 | gray))) }
}

/// 32-битный битмап. Пиксели действительны, пока он жив.
unsafe fn dib<'a>(size: i32) -> Result<(Owned<HBITMAP>, &'a mut [u32])> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = Owned::new(CreateDIBSection(
            None,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (size * size) as usize);
        Ok((bitmap, pixels))
    }
}

/// Закрашивает контур в формате SVG. Понимает только абсолютные команды M, L, H, V, C и Z,
/// которых достаточно для значков выше.
unsafe fn fill(dc: HDC, path: &str, scale: f32, gray: u8) {
    let to_point = |x: f32, y: f32| POINT {
        x: ((x - ORIGIN.0) * scale).round() as i32,
        y: ((y - ORIGIN.1) * scale).round() as i32,
    };
    unsafe {
        let _ = BeginPath(dc);
        let (mut x, mut y) = (0.0, 0.0);
        let mut rest = path;
        while let Some(command) = rest.chars().next() {
            let tail = &rest[1..];
            let end = tail
                .find(|c: char| c.is_ascii_alphabetic())
                .unwrap_or(tail.len());
            let numbers: Vec<f32> = tail[..end]
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            rest = &tail[end..];
            match (command, numbers.as_slice()) {
                ('M', &[nx, ny]) => {
                    (x, y) = (nx, ny);
                    let p = to_point(x, y);
                    let _ = MoveToEx(dc, p.x, p.y, None);
                    continue;
                }
                ('L', &[nx, ny]) => (x, y) = (nx, ny),
                ('H', &[nx]) => x = nx,
                ('V', &[ny]) => y = ny,
                ('C', &[x1, y1, x2, y2, nx, ny]) => {
                    (x, y) = (nx, ny);
                    let points = [to_point(x1, y1), to_point(x2, y2), to_point(x, y)];
                    let _ = PolyBezierTo(dc, &points);
                    continue;
                }
                _ => {
                    let _ = CloseFigure(dc);
                    continue;
                }
            }
            let p = to_point(x, y);
            let _ = LineTo(dc, p.x, p.y);
        }
        let _ = EndPath(dc);

        let brush = gray_brush(gray);
        let previous = SelectObject(dc, (*brush).into());
        let _ = FillPath(dc);
        SelectObject(dc, previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_follows_volume_and_mute() {
        use SpeakerIcon::{Bars, Muted};
        for (level, bars) in [
            (0.0, 0),
            (0.01, 1),
            (0.33, 1),
            (0.34, 2),
            (0.66, 2),
            (0.67, 3),
        ] {
            assert_eq!(SpeakerIcon::from_state(Some((level, false))), Bars(bars));
        }
        assert_eq!(SpeakerIcon::from_state(Some((0.5, true))), Muted);
        assert_eq!(SpeakerIcon::from_state(None), Muted);
    }

    #[test]
    fn bars_are_symmetric_and_do_not_touch() {
        for size in [16, 20, 24, 32, 40, 48] {
            let [left, middle, right] = [0, 1, 2].map(|i| bar_rect(size, i));
            assert_eq!(left.left + right.right, size, "{size}");
            assert_eq!(middle.left + middle.right, size, "{size}");
            assert!(
                left.right < middle.left && middle.right < right.left,
                "{size}"
            );
        }
    }

    #[test]
    fn more_volume_means_more_bright_pixels() {
        let ink = |bars| {
            let mask = coverage(16, SpeakerIcon::Bars(bars)).unwrap();
            mask.into_iter().map(u32::from).sum::<u32>()
        };
        assert!(ink(0) < ink(1) && ink(1) < ink(2) && ink(2) < ink(3));
    }
}
