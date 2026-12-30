//! Всплывающее окно со списком устройств и ползунками.
//!
//! Окно и все его ресурсы существуют, только пока оно открыто.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use audio_switcher::audio::{Audio, Device, Direction, Volume};
use audio_switcher::lang::{Lang, Text};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DeleteDC, FillRect, GdiFlush, GetMonitorInfoW, HBITMAP,
    HDC, HFONT, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromRect, PS_SOLID, RoundRect,
    ScreenToClient, SelectObject,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE,
    VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, KillTimer, LoadCursorW,
    RegisterClassW, SPI_GETCLIENTAREAANIMATION, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetForegroundWindow, SetTimer, ShowWindow, SystemParametersInfoW, ULW_ALPHA,
    UpdateLayeredWindow, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{Error, Owned, PCWSTR, Result, w};

use crate::apo::{self, Apo};
use crate::show_error;
use crate::theme::{self, Theme, draw_text};

mod equalizer;

const CLASS: PCWSTR = w!("AudioSwitcher.Popup");
const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 500;
const FRAME_TIMER: usize = 2;
const FRAME_MS: u32 = 15;
/// Длительность плавного перехода подсветки.
const FADE: Duration = Duration::from_millis(220);
/// За сколько окно выезжает из-за панели задач или уезжает за неё.
const SLIDE: Duration = Duration::from_millis(250);
const STEP: f32 = 0.02;
const VK_M: u16 = b'M' as u16;
const VK_E: u16 = b'E' as u16;

thread_local! {
    /// Нельзя держать заимствование во время вызовов, которые синхронно шлют
    /// сообщения этому же окну (`DestroyWindow`, `ReleaseCapture` и подобных).
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
    static CLOSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub fn register(instance: HINSTANCE) -> Result<()> {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

/// Обрабатывает щелчок по иконке. Нажатие на неё забирает фокус, и открытое окно
/// успевает закрыться само, поэтому сразу после этого открывать его снова нельзя.
pub fn toggle(anchor: Option<RECT>) -> Result<()> {
    let just_closed = CLOSED_AT
        .get()
        .is_some_and(|at| at.elapsed() < Duration::from_millis(250));
    if is_visible() {
        close();
    } else if !just_closed {
        open(anchor)?;
    }
    Ok(())
}

/// Открыто и не в процессе закрытия.
fn is_visible() -> bool {
    with_popup(|p| !p.closing) == Some(true)
}
pub fn open(anchor: Option<RECT>) -> Result<()> {
    if is_visible() {
        return Ok(());
    }
    // Прежнее окно могло ещё не доиграть закрытие.
    destroy();
    let audio = Audio::new()?;
    let rows = load_rows(&audio)?;
    let (work, dpi) = monitor(anchor)?;
    let layout = Layout::new(&directions(&rows), dpi);
    let place = Placement { anchor, work };
    let RECT {
        left,
        top,
        right,
        bottom,
    } = place.window(&layout);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            CLASS,
            w!("AudioSwitcher"),
            WS_POPUP,
            left,
            top,
            right - left,
            bottom - top,
            None,
            None,
            None,
            None,
        )?;
        let popup = Popup {
            hwnd,
            audio,
            rows,
            theme: Theme::current(),
            fonts: Fonts::new(&layout),
            text: Lang::current().text(),
            layout,
            place,
            hover: None,
            drag: None,
            focus: None,
            apo: Apo::open(),
            view: None,
            last_frame: None,
            shown: 0.0,
            closing: false,
        };
        POPUP.set(Some(popup));
        SetTimer(Some(hwnd), REFRESH_TIMER, REFRESH_MS, None);
        // Сначала убираем окно за край, иначе оно мелькнёт на своём месте.
        with_popup(|p| p.present());
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        with_popup(|p| {
            p.present();
            p.animate();
        });
    }
    Ok(())
}

/// Начинает закрытие: окно уничтожится, когда доиграет анимация.
pub fn close() {
    if !is_visible() {
        return;
    }
    CLOSED_AT.set(Some(Instant::now()));
    if !animations_enabled() {
        destroy();
        return;
    }
    with_popup(|p| {
        p.closing = true;
        p.drag = None;
        p.hover = None;
        let _ = unsafe { KillTimer(Some(p.hwnd), REFRESH_TIMER) };
        p.animate();
    });
}

/// Уничтожает окно сразу.
pub fn destroy() {
    if let Some(popup) = POPUP.take() {
        let _ = unsafe { DestroyWindow(popup.hwnd) };
    }
}

/// Рабочая область и DPI монитора, на котором находится иконка.
fn monitor(anchor: Option<RECT>) -> Result<(RECT, i32)> {
    unsafe {
        let monitor = MonitorFromRect(&anchor.unwrap_or_default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let (mut dpi, mut dpi_y) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y)?;
        Ok((info.rcWork, dpi as i32))
    }
}

struct Placement {
    anchor: Option<RECT>,
    work: RECT,
}

impl Placement {
    /// Окно у иконки, целиком внутри рабочей области.
    fn window(&self, layout: &Layout) -> RECT {
        let (width, height) = (layout.px(WIDTH), layout.height);
        let margin = layout.px(12);
        let work = self.work;
        let (min_x, max_x) = (work.left + margin, work.right - margin - width);
        let (min_y, max_y) = (work.top + margin, work.bottom - margin - height);
        let (left, top) = match self.anchor {
            Some(icon) => {
                let center = (icon.left + icon.right) / 2;
                let upper = (icon.top + icon.bottom) / 2 < (work.top + work.bottom) / 2;
                (center - width / 2, if upper { min_y } else { max_y })
            }
            None => (max_x, max_y),
        };
        let left = left.min(max_x).max(min_x);
        let top = top.max(min_y);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

impl Placement {
    /// Какие строки окна попадают в рабочую область, если его верх на высоте `top`.
    fn visible_rows(&self, top: i32, height: i32) -> (i32, i32) {
        let from = (self.work.top - top).clamp(0, height);
        let to = (self.work.bottom - top).clamp(from, height);
        (from, to)
    }

    /// Насколько окно смещено по вертикали, когда выехало на долю `shown`.
    /// В начале пути оно целиком за краем рабочей области со стороны панели задач:
    /// снизу, а если панель сверху, то сверху.
    fn shift(&self, layout: &Layout, shown: f32) -> i32 {
        let window = self.window(layout);
        let upper = (window.top + window.bottom) / 2 < (self.work.top + self.work.bottom) / 2;
        let hidden = if upper && self.anchor.is_some() {
            self.work.top - window.bottom
        } else {
            self.work.bottom - window.top
        };
        // Быстрый старт и мягкая остановка, при закрытии то же в обратном порядке.
        let travelled = 1.0 - (1.0 - shown).powi(3);
        ((1.0 - travelled) * hidden as f32).round() as i32
    }
}

struct Row {
    device: Device,
    volume: Volume,
    level: f32,
    muted: bool,
    /// Ход анимации подсветки от 0 до 1: основное устройство и наведение мыши.
    glow: f32,
    hover: f32,
    /// Можно ли настроить эквалайзер этого устройства.
    equalizer: bool,
}

impl Row {
    fn new(device: Device) -> Result<Self> {
        let volume = device.volume()?;
        let (level, muted) = (volume.level()?, volume.muted()?);
        let glow = if device.is_default { 1.0 } else { 0.0 };
        Ok(Self {
            equalizer: apo::installed_on(&device.id),
            device,
            volume,
            level,
            muted,
            glow,
            hover: 0.0,
        })
    }

    fn same_as(&self, other: &Self) -> bool {
        self.device.id == other.device.id
            && self.device.name == other.device.name
            && self.device.is_default == other.device.is_default
            && self.level == other.level
            && self.muted == other.muted
            && self.equalizer == other.equalizer
    }

    fn set_level(&mut self, level: f32) -> Result<()> {
        let level = level.clamp(0.0, 1.0);
        self.volume.set_level(level)?;
        self.level = level;
        // Как в Windows, ползунок включает звук. Микрофон так включать нельзя:
        // его могли отключить намеренно.
        if self.muted && level > 0.0 && self.device.direction == Direction::Output {
            self.set_muted(false)?;
        }
        Ok(())
    }

    fn set_muted(&mut self, muted: bool) -> Result<()> {
        self.volume.set_muted(muted)?;
        self.muted = muted;
        Ok(())
    }
}

/// Устройство, отключённое во время чтения, просто пропускается.
fn load_rows(audio: &Audio) -> Result<Vec<Row>> {
    let devices = audio.all_devices()?;
    Ok(devices
        .into_iter()
        .filter_map(|d| Row::new(d).ok())
        .collect())
}

fn directions(rows: &[Row]) -> Vec<Direction> {
    rows.iter().map(|row| row.device.direction).collect()
}

// Размеры при масштабе 100 %.
const WIDTH: i32 = 360;
const PADDING: i32 = 8;
const HEADER: i32 = 32;
const ROW: i32 = 68;
const EMPTY: i32 = 64;
const THUMB: i32 = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Name(usize),
    Mute(usize),
    Slider(usize),
    Equalizer(usize),
}

impl Hit {
    fn row(self) -> usize {
        match self {
            Self::Name(i) | Self::Mute(i) | Self::Slider(i) | Self::Equalizer(i) => i,
        }
    }
}

struct Layout {
    dpi: i32,
    headers: Vec<(Direction, i32)>,
    rows: Vec<i32>,
    height: i32,
}

impl Layout {
    fn new(directions: &[Direction], dpi: i32) -> Self {
        let mut layout = Self {
            dpi,
            headers: vec![],
            rows: vec![],
            height: 0,
        };
        let mut y = PADDING;
        let mut previous = None;
        for &direction in directions {
            if previous != Some(direction) {
                layout.headers.push((direction, layout.px(y)));
                y += HEADER;
                previous = Some(direction);
            }
            layout.rows.push(layout.px(y));
            y += ROW;
        }
        if directions.is_empty() {
            y += EMPTY;
        }
        layout.height = layout.px(y + PADDING);
        layout
    }

    fn px(&self, value: i32) -> i32 {
        (value * self.dpi + 48) / 96
    }

    fn rect(&self, y: i32, left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left: self.px(left),
            top: y + self.px(top),
            right: self.px(right),
            bottom: y + self.px(bottom),
        }
    }

    fn row(&self, i: usize) -> RECT {
        self.rect(self.rows[i], PADDING, 0, WIDTH - PADDING, ROW - 2)
    }

    fn name(&self, i: usize) -> RECT {
        self.rect(self.rows[i], PADDING, 0, WIDTH - PADDING, 34)
    }

    fn equalizer(&self, i: usize) -> RECT {
        self.rect(self.rows[i], WIDTH - 46, 4, WIDTH - 14, 32)
    }

    fn mute(&self, i: usize) -> RECT {
        self.rect(self.rows[i], 12, 34, 44, 64)
    }

    fn slider(&self, i: usize) -> RECT {
        self.rect(self.rows[i], 48, 34, 300, 64)
    }

    fn percent(&self, i: usize) -> RECT {
        self.rect(self.rows[i], 300, 34, WIDTH - 16, 64)
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        (0..self.rows.len()).find_map(|i| {
            if inside(self.equalizer(i)) {
                Some(Hit::Equalizer(i))
            } else if inside(self.name(i)) {
                Some(Hit::Name(i))
            } else if inside(self.mute(i)) {
                Some(Hit::Mute(i))
            } else if inside(self.slider(i)) {
                Some(Hit::Slider(i))
            } else {
                None
            }
        })
    }

    /// Начало и конец хода центра бегунка.
    fn travel(&self, i: usize) -> (i32, i32) {
        let slider = self.slider(i);
        let inset = self.px(THUMB) / 2;
        (slider.left + inset, slider.right - inset)
    }

    fn level_at(&self, i: usize, x: i32) -> f32 {
        let (start, end) = self.travel(i);
        ((x - start) as f32 / (end - start) as f32).clamp(0.0, 1.0)
    }

    fn thumb_x(&self, i: usize, level: f32) -> i32 {
        let (start, end) = self.travel(i);
        start + ((end - start) as f32 * level).round() as i32
    }
}

struct Fonts {
    text: Owned<HFONT>,
    header: Owned<HFONT>,
    icon: Owned<HFONT>,
    thumb: Owned<HFONT>,
}

impl Fonts {
    fn new(layout: &Layout) -> Self {
        Self {
            text: theme::text_font(layout.px(14), 400),
            header: theme::text_font(layout.px(12), 600),
            icon: theme::glyph_font(layout.px(16)),
            thumb: theme::glyph_font(layout.px(THUMB)),
        }
    }
}

/// Сдвигает значение к цели не больше чем на `delta`.
fn approach(value: f32, target: f32, delta: f32) -> f32 {
    value + (target - value).clamp(-delta, delta)
}

/// Плавный разгон и торможение вместо равномерного движения.
fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Включены ли эффекты анимации в настройках Windows.
fn animations_enabled() -> bool {
    let mut enabled = windows_core::BOOL(1);
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    enabled.as_bool()
}

/// 32-битный битмап в памяти с выбранным для него контекстом рисования.
struct Surface {
    dc: HDC,
    pixels: *mut u32,
    _bitmap: Owned<HBITMAP>,
}

impl Surface {
    fn new(width: i32, height: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = Owned::new(CreateDIBSection(
                None,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )?);
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            SelectObject(dc, (*bitmap).into());
            Ok(Self {
                dc,
                pixels: bits.cast(),
                _bitmap: bitmap,
            })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // Контекст удаляется раньше битмапа, который в нём выбран.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

/// На сколько пикселей центр точки находится внутри скруглённого прямоугольника.
/// У самого края и снаружи значение меньше половины.
fn depth_inside(x: i32, y: i32, width: i32, height: i32, radius: f32) -> f32 {
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    let (width, height) = (width as f32, height as f32);
    let dx = x - x.clamp(radius, width - radius);
    let dy = y - y.clamp(radius, height - radius);
    if dx == 0.0 && dy == 0.0 {
        x.min(width - x).min(y).min(height - y)
    } else {
        radius - dx.hypot(dy)
    }
}

fn fill(dc: HDC, rect: RECT, color: COLORREF) {
    unsafe {
        let brush = Owned::new(CreateSolidBrush(color));
        FillRect(dc, &rect, *brush);
    }
}

/// Прямоугольник со скруглёнными углами и рамкой.
fn card(dc: HDC, rect: RECT, color: COLORREF, border: COLORREF, width: i32, round: i32) {
    unsafe {
        let brush = Owned::new(CreateSolidBrush(color));
        let pen = Owned::new(CreatePen(PS_SOLID, width, border));
        let old_brush = SelectObject(dc, (*brush).into());
        let old_pen = SelectObject(dc, (*pen).into());
        let _ = RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            round,
            round,
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
    }
}

struct Popup {
    hwnd: HWND,
    audio: Audio,
    rows: Vec<Row>,
    layout: Layout,
    place: Placement,
    theme: Theme,
    fonts: Fonts,
    text: &'static Text,
    hover: Option<Hit>,
    drag: Option<usize>,
    focus: Option<usize>,
    /// `None`, если Equalizer APO не установлена.
    apo: Option<Apo>,
    /// Открытый эквалайзер вместо списка устройств.
    view: Option<equalizer::View>,
    /// Время прошлого кадра, пока идёт анимация.
    last_frame: Option<Instant>,
    /// Какую часть пути окно выехало, от 0 до 1.
    shown: f32,
    closing: bool,
}

impl Popup {
    /// Выводит кадр: содержимое, положение и размер Windows получает одной операцией,
    /// поэтому при выезде не бывает ещё не нарисованных частей. Строки за пределами
    /// рабочей области не показываются, и окно выезжает из-за панели задач.
    fn present(&self) {
        let rest = self.place.window(&self.layout);
        let top = rest.top + self.place.shift(&self.layout, self.shown);
        let (width, height) = (self.layout.px(WIDTH), self.layout.height);
        let (from, to) = self.place.visible_rows(top, height);
        let Ok(surface) = self.compose() else {
            return;
        };
        // Пустой кадр Windows не принимает: пока окно за краем, это прозрачная строка.
        let from = from.min(height - 1);
        let rows = (to - from).max(1);
        let position = POINT {
            x: rest.left,
            y: top + from,
        };
        let size = SIZE {
            cx: width,
            cy: rows,
        };
        let source = POINT { x: 0, y: from };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: if to > from { 255 } else { 0 },
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&position),
                Some(&size),
                Some(surface.dc),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
    }

    /// Рисует окно целиком в память, со скруглёнными углами и рамкой.
    fn compose(&self) -> Result<Surface> {
        let (width, height) = (self.layout.px(WIDTH), self.layout.height);
        let surface = Surface::new(width, height)?;
        self.draw(surface.dc);
        let _ = unsafe { GdiFlush() };
        let radius = self.layout.px(8) as f32;
        let border = self.theme.border;
        // COLORREF хранит байты в порядке BGR, а пиксели битмапа в RGB.
        let border = [border.0 & 0xFF, border.0 >> 8 & 0xFF, border.0 >> 16 & 0xFF];
        let thickness = self.layout.px(1) as f32;
        // Пока кадр не передан окну, к пикселям больше никто не обращается.
        let pixels =
            unsafe { std::slice::from_raw_parts_mut(surface.pixels, (width * height) as usize) };
        for (y, line) in pixels.chunks_mut(width as usize).enumerate() {
            for (x, pixel) in line.iter_mut().enumerate() {
                let depth = depth_inside(x as i32, y as i32, width, height, radius);
                let alpha = (depth + 0.5).clamp(0.0, 1.0);
                let edge = (thickness + 0.5 - depth).clamp(0.0, 1.0);
                let channel = |shift: u32, border: u32| {
                    let base = (*pixel >> shift & 0xFF) as f32;
                    let value = base + (border as f32 - base) * edge;
                    // Прозрачность у слоёного окна заранее умножена на цвет.
                    ((value * alpha).round() as u32) << shift
                };
                let color = channel(16, border[0]) | channel(8, border[1]) | channel(0, border[2]);
                *pixel = ((alpha * 255.0).round() as u32) << 24 | color;
            }
        }
        Ok(surface)
    }
    /// Продвигает подсветку на долю перехода. Возвращает `true`, пока есть что менять.
    fn advance(&mut self, delta: f32) -> bool {
        let mut moving = false;
        for (i, row) in self.rows.iter_mut().enumerate() {
            let glow = f32::from(u8::from(row.device.is_default));
            let hover = f32::from(u8::from(self.hover == Some(Hit::Name(i))));
            row.glow = approach(row.glow, glow, delta);
            row.hover = approach(row.hover, hover, delta);
            moving |= row.glow != glow || row.hover != hover;
        }
        let shown = if self.closing { 0.0 } else { 1.0 };
        let step = delta * FADE.as_secs_f32() / SLIDE.as_secs_f32();
        self.shown = approach(self.shown, shown, step);
        moving || self.shown != shown
    }

    /// Запускает переход. Таймер кадров работает только до его конца.
    fn animate(&mut self) {
        if !animations_enabled() {
            self.advance(1.0);
        } else if self.last_frame.is_none() && self.advance(0.0) {
            self.last_frame = Some(Instant::now());
            unsafe { SetTimer(Some(self.hwnd), FRAME_TIMER, FRAME_MS, None) };
        }
        self.present();
    }

    /// Возвращает `true`, когда окно закрылось и его пора уничтожить.
    fn frame(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = self.last_frame.map_or(Duration::ZERO, |last| now - last);
        if self.advance(elapsed.as_secs_f32() / FADE.as_secs_f32()) {
            self.last_frame = Some(now);
        } else {
            self.last_frame = None;
            let _ = unsafe { KillTimer(Some(self.hwnd), FRAME_TIMER) };
        }
        self.present();
        self.closing && self.shown == 0.0
    }

    /// Перечитывает устройства. Возвращает новое место окна, если список изменился.
    fn refresh(&mut self) -> Result<Option<RECT>> {
        if self.drag.is_some() {
            return Ok(None);
        }
        let mut rows = load_rows(&self.audio)?;
        let same = rows.len() == self.rows.len()
            && rows
                .iter()
                .zip(&self.rows)
                .all(|(new, old)| new.same_as(old));
        if same {
            return Ok(None);
        }
        let changed = directions(&rows) != directions(&self.rows);
        for row in &mut rows {
            if let Some(old) = self.rows.iter().find(|old| old.device.id == row.device.id) {
                (row.glow, row.hover) = (old.glow, old.hover);
            }
        }
        self.rows = rows;
        if self.view.is_some() {
            self.present();
            return Ok(None);
        }
        if !changed {
            self.animate();
            return Ok(None);
        }
        self.layout = Layout::new(&directions(&self.rows), self.layout.dpi);
        self.hover = None;
        self.focus = None;
        self.animate();
        Ok(Some(self.place.window(&self.layout)))
    }

    fn make_default(&mut self, i: usize) -> Result<()> {
        self.audio.set_default(&self.rows[i].device)?;
        self.refresh()?;
        Ok(())
    }

    /// Ошибка здесь означает, что устройство пропало: список обновится по таймеру.
    fn set_level(&mut self, i: usize, level: f32) {
        let _ = self.rows[i].set_level(level);
        self.present();
    }

    fn toggle_mute(&mut self, i: usize) {
        let muted = !self.rows[i].muted;
        let _ = self.rows[i].set_muted(muted);
        self.present();
    }

    /// Без Equalizer APO на месте её кнопки остаётся название устройства.
    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        match self.layout.hit(x, y) {
            Some(Hit::Equalizer(i)) if !self.rows[i].equalizer => Some(Hit::Name(i)),
            hit => hit,
        }
    }

    fn mouse_down(&mut self, x: i32, y: i32) -> Result<()> {
        self.focus = None;
        if self.view.is_some() {
            return self.equalizer_down(x, y);
        }
        match self.hit(x, y) {
            Some(Hit::Equalizer(i)) => self.open_equalizer(i),
            Some(Hit::Name(i)) => self.make_default(i)?,
            Some(Hit::Mute(i)) => self.toggle_mute(i),
            Some(Hit::Slider(i)) => {
                self.drag = Some(i);
                unsafe { SetCapture(self.hwnd) };
                self.set_level(i, self.layout.level_at(i, x));
            }
            None => {}
        }
        Ok(())
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        if self.view.is_some() {
            if let Err(e) = self.equalizer_drag(y) {
                self.drag = None;
                show_error(&e);
            }
            return;
        }
        if let Some(i) = self.drag {
            self.set_level(i, self.layout.level_at(i, x));
            return;
        }
        let hover = self.hit(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.animate();
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    fn wheel(&mut self, x: i32, y: i32, notches: f32) -> Result<()> {
        if self.view.is_some() {
            return self.equalizer_wheel(x, y, notches);
        }
        if let Some(hit) = self.layout.hit(x, y) {
            let i = hit.row();
            self.set_level(i, self.rows[i].level + notches * STEP);
        }
        Ok(())
    }

    fn key(&mut self, key: u16) -> Result<()> {
        if self.view.is_some() {
            return self.equalizer_key(key);
        }
        let Some(last) = self.rows.len().checked_sub(1) else {
            return Ok(());
        };
        let current = self.focus;
        if key == VK_DOWN.0 {
            self.focus = Some(current.map_or(0, |i| (i + 1).min(last)));
        } else if key == VK_UP.0 {
            self.focus = Some(current.map_or(last, |i| i.saturating_sub(1)));
        } else if let Some(i) = current {
            if key == VK_LEFT.0 {
                self.set_level(i, self.rows[i].level - STEP);
            } else if key == VK_RIGHT.0 {
                self.set_level(i, self.rows[i].level + STEP);
            } else if key == VK_E && self.rows[i].equalizer {
                self.open_equalizer(i);
            } else if key == VK_M {
                self.toggle_mute(i);
            } else if key == VK_RETURN.0 || key == VK_SPACE.0 {
                self.make_default(i)?;
            }
        }
        self.present();
        Ok(())
    }

    fn draw(&self, dc: HDC) {
        let Self {
            layout,
            theme,
            fonts,
            text,
            ..
        } = self;
        let fill = |rect, color| fill(dc, rect, color);
        let card = |rect, color, border| card(dc, rect, color, border, layout.px(1), layout.px(8));
        let window = RECT {
            left: 0,
            top: 0,
            right: layout.px(WIDTH),
            bottom: layout.height,
        };
        fill(window, theme.background);
        if let Some(view) = &self.view {
            self.draw_equalizer(dc, view);
            return;
        }

        if self.rows.is_empty() {
            let empty = text.no_devices;
            draw_text(dc, &fonts.text, theme.secondary, window, empty, DT_CENTER);
        }
        for &(direction, y) in &layout.headers {
            let title = text.direction(direction);
            let rect = layout.rect(y, 16, 0, WIDTH - 16, HEADER);
            draw_text(dc, &fonts.header, theme.secondary, rect, title, DT_LEFT);
        }

        for (i, row) in self.rows.iter().enumerate() {
            let glow = ease(row.glow);
            let idle = theme::mix(theme.background, theme.hover, ease(row.hover));
            let base = theme::mix(idle, theme.active, glow);
            let focused = self.focus == Some(i);
            card(
                layout.row(i),
                base,
                if focused { theme.accent } else { base },
            );
            // Полоска у левого края карточки вырастает из середины.
            let strip = layout.rect(layout.rows[i], PADDING, 16, PADDING + 3, ROW - 18);
            let middle = (strip.top + strip.bottom) / 2;
            let half = ((strip.bottom - strip.top) as f32 / 2.0 * glow).round() as i32;
            if half > 0 {
                fill(
                    RECT {
                        top: middle - half,
                        bottom: middle + half,
                        ..strip
                    },
                    theme.accent,
                );
            }
            if self.hover == Some(Hit::Mute(i)) {
                let color = theme::mix(theme.hover, theme.background, glow);
                card(layout.mute(i), color, color);
            }
            let name = layout.name(i);
            let label = RECT {
                left: layout.px(20),
                right: if row.equalizer {
                    layout.equalizer(i).left - layout.px(4)
                } else {
                    name.right - layout.px(8)
                },
                ..name
            };
            draw_text(
                dc,
                &fonts.text,
                theme::mix(theme.secondary, theme.text, glow),
                label,
                &row.device.name,
                DT_LEFT | DT_END_ELLIPSIS,
            );

            if row.equalizer {
                let button = layout.equalizer(i);
                if self.hover == Some(Hit::Equalizer(i)) {
                    let color = theme::mix(theme.hover, theme.background, glow);
                    card(button, color, color);
                }
                let on = self
                    .apo
                    .as_ref()
                    .is_some_and(|a| a.setting(&row.device.id).enabled);
                let color = if on { theme.accent } else { theme.secondary };
                draw_text(
                    dc,
                    &fonts.icon,
                    color,
                    button,
                    theme::GLYPH_EQUALIZER,
                    DT_CENTER,
                );
            }

            let glyph = match (row.device.direction, row.muted) {
                (Direction::Output, false) => theme::GLYPH_SPEAKER,
                (Direction::Output, true) => theme::GLYPH_SPEAKER_OFF,
                (Direction::Input, false) => theme::GLYPH_MIC,
                (Direction::Input, true) => theme::GLYPH_MIC_OFF,
            };
            draw_text(
                dc,
                &fonts.icon,
                theme.text,
                layout.mute(i),
                glyph,
                DT_CENTER,
            );

            let slider = layout.slider(i);
            let (start, end) = layout.travel(i);
            let x = layout.thumb_x(i, row.level);
            let top = (slider.top + slider.bottom) / 2 - layout.px(2);
            let bottom = top + layout.px(4);
            let filled = if row.muted { theme.track } else { theme.accent };
            fill(
                RECT {
                    left: x,
                    top,
                    right: end,
                    bottom,
                },
                theme.track,
            );
            fill(
                RECT {
                    left: start,
                    top,
                    right: x,
                    bottom,
                },
                filled,
            );
            let half = layout.px(THUMB);
            let thumb = RECT {
                left: x - half,
                right: x + half,
                ..slider
            };
            draw_text(
                dc,
                &fonts.thumb,
                filled,
                thumb,
                theme::GLYPH_THUMB,
                DT_CENTER,
            );

            let percent = format!("{:.0}%", row.level * 100.0);
            draw_text(
                dc,
                &fonts.text,
                theme.secondary,
                layout.percent(i),
                &percent,
                DT_RIGHT,
            );
        }
    }
}

/// `None`, если окна нет или оно уже обрабатывает другое сообщение.
fn with_popup<T>(f: impl FnOnce(&mut Popup) -> T) -> Option<T> {
    POPUP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let x = i32::from(lparam.0 as i16);
    let y = i32::from((lparam.0 >> 16) as i16);
    let result = match msg {
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF == WA_INACTIVE => {
            close();
            None
        }
        WM_TIMER if wparam.0 == FRAME_TIMER => {
            if with_popup(Popup::frame) == Some(true) {
                destroy();
            }
            None
        }
        WM_TIMER => {
            // Временный сбой чтения не страшен: следующая попытка через полсекунды.
            // Новый кадр, если что-то изменилось, выводит сам `refresh`.
            with_popup(|p| p.refresh().map(|_| ()).unwrap_or_default());
            None
        }
        // Закрывающееся окно уже не реагирует на ввод.
        WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_KEYDOWN if !is_visible() => None,
        WM_LBUTTONDOWN => with_popup(|p| p.mouse_down(x, y)),
        WM_LBUTTONUP => {
            let _ = unsafe { ReleaseCapture() };
            None
        }
        WM_CAPTURECHANGED => {
            with_popup(|p| p.drag = None);
            None
        }
        WM_MOUSEMOVE => {
            with_popup(|p| p.mouse_move(x, y));
            None
        }
        WM_MOUSELEAVE => {
            with_popup(|p| {
                p.hover = None;
                p.animate();
            });
            None
        }
        WM_MOUSEWHEEL => {
            let mut point = POINT { x, y };
            let _ = unsafe { ScreenToClient(hwnd, &mut point) };
            let notches = f32::from((wparam.0 >> 16) as i16) / 120.0;
            with_popup(|p| p.wheel(point.x, point.y, notches))
        }
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
            // Из эквалайзера Esc возвращает к списку, из списка закрывает окно.
            let returned = with_popup(|p| {
                let open = p.view.is_some();
                if open {
                    p.close_equalizer();
                }
                open
            });
            if returned != Some(true) {
                close();
            }
            None
        }
        WM_KEYDOWN => with_popup(|p| p.key(wparam.0 as u16)),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };
    if let Some(Err(e)) = result {
        show_error(&e);
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{CreateCompatibleBitmap, GetDC, GetPixel, ReleaseDC};

    const DEVICES: [Direction; 3] = [Direction::Output, Direction::Output, Direction::Input];

    /// Меняет основное устройство только в памяти окна, настоящий звук не трогает.
    #[test]
    fn highlight_fades_between_devices() {
        let _com = audio_switcher::audio::Com::init().unwrap();
        let audio = Audio::new().unwrap();
        let rows = load_rows(&audio).unwrap();
        let layout = Layout::new(&directions(&rows), 96);
        let mut popup = Popup {
            hwnd: HWND::default(),
            audio,
            rows,
            theme: Theme::current(),
            fonts: Fonts::new(&layout),
            text: Lang::current().text(),
            layout,
            place: Placement {
                anchor: None,
                work: RECT::default(),
            },
            hover: None,
            drag: None,
            focus: None,
            apo: None,
            view: None,
            last_frame: None,
            shown: 1.0,
            closing: false,
        };
        let outputs = popup
            .rows
            .iter()
            .filter(|r| r.device.direction == Direction::Output);
        if outputs.count() < 2 {
            return; // Переключать не между чем.
        }
        let old = popup.rows.iter().position(|r| r.device.is_default).unwrap();
        let new = usize::from(old == 0);
        popup.rows[old].device.is_default = false;
        popup.rows[new].device.is_default = true;

        let background = |popup: &Popup, i: usize| unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let (width, height) = (popup.layout.px(WIDTH), popup.layout.height);
            let bitmap = Owned::new(CreateCompatibleBitmap(screen, width, height));
            let previous = SelectObject(dc, (*bitmap).into());
            popup.draw(dc);
            let row = popup.layout.row(i);
            let color = GetPixel(dc, row.right - 5, row.top + 33);
            SelectObject(dc, previous);
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            color
        };
        let (idle, active) = (popup.theme.background, popup.theme.active);
        assert_eq!(background(&popup, old), active);
        assert_eq!(background(&popup, new), idle);
        popup.advance(0.5);
        for i in [old, new] {
            let color = background(&popup, i);
            assert!(color != active && color != idle);
        }
        popup.advance(0.6);
        assert!(!popup.advance(0.0));
        assert_eq!(background(&popup, old), idle);
        assert_eq!(background(&popup, new), active);
    }

    #[test]
    fn slider_position_round_trips() {
        for dpi in [96, 120, 144, 192] {
            let layout = Layout::new(&DEVICES, dpi);
            for percent in 0..=100 {
                let level = percent as f32 / 100.0;
                let back = layout.level_at(1, layout.thumb_x(1, level));
                assert!(
                    (back - level).abs() < 0.005,
                    "{dpi} dpi, {percent}%: {back}"
                );
            }
            assert_eq!(layout.level_at(0, -1000), 0.0);
            assert_eq!(layout.level_at(0, 10_000), 1.0);
        }
    }

    #[test]
    fn controls_do_not_overlap_and_are_clickable() {
        let layout = Layout::new(&DEVICES, 144);
        let center = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        for i in 0..DEVICES.len() {
            for (rect, hit) in [
                (layout.name(i), Hit::Name(i)),
                (layout.mute(i), Hit::Mute(i)),
                (layout.slider(i), Hit::Slider(i)),
            ] {
                let (x, y) = center(rect);
                assert_eq!(layout.hit(x, y), Some(hit));
                assert!(rect.bottom <= layout.height);
            }
        }
        assert_eq!(layout.headers.len(), 2);
        assert_eq!(layout.hit(0, 0), None);
    }

    #[test]
    fn window_slides_from_the_taskbar_side() {
        let layout = Layout::new(&DEVICES, 96);
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let icon = |top| RECT {
            left: 1800,
            top,
            right: 1820,
            bottom: top + 20,
        };
        let hidden = layout.height + 12;
        for (anchor, start) in [
            (Some(icon(1040)), hidden),
            (Some(icon(-30)), -hidden),
            (None, hidden),
        ] {
            let place = Placement { anchor, work };
            assert_eq!(place.shift(&layout, 0.0), start);
            assert_eq!(place.shift(&layout, 1.0), 0);
        }
    }

    #[test]
    fn corners_are_round_and_edges_are_solid() {
        let alpha = |x, y| (depth_inside(x, y, 360, 400, 8.0) + 0.5).clamp(0.0, 1.0);
        for (x, y) in [(0, 0), (359, 0), (0, 399), (359, 399)] {
            assert_eq!(alpha(x, y), 0.0);
        }
        for (x, y) in [(180, 0), (0, 200), (359, 200), (180, 399), (180, 200)] {
            assert_eq!(alpha(x, y), 1.0);
        }
    }

    #[test]
    fn only_the_part_inside_work_area_is_visible() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let place = Placement { anchor: None, work };
        assert_eq!(place.visible_rows(500, 400), (0, 400));
        assert_eq!(place.visible_rows(832, 400), (0, 200));
        assert_eq!(place.visible_rows(1032, 400), (0, 0));
        assert_eq!(place.visible_rows(-100, 400), (100, 400));
        assert_eq!(place.visible_rows(-500, 400), (400, 400));
    }

    #[test]
    fn window_stays_inside_work_area() {
        let layout = Layout::new(&DEVICES, 96);
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let corner = RECT {
            left: 1900,
            top: 1040,
            right: 1920,
            bottom: 1072,
        };
        for anchor in [None, Some(corner)] {
            let window = Placement { anchor, work }.window(&layout);
            assert_eq!((window.right, window.bottom), (1908, 1020));
        }
        let top_left = RECT {
            left: 0,
            top: -40,
            right: 20,
            bottom: 0,
        };
        let window = Placement {
            anchor: Some(top_left),
            work,
        }
        .window(&layout);
        assert_eq!((window.left, window.top), (12, 12));
    }
}
