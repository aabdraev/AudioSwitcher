//! Вид эквалайзера одного устройства внутри всплывающего окна.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, HDC};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetCapture, VK_BACK, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows_core::Result;

use super::{Layout, PADDING, Popup, THUMB, WIDTH, card, directions, fill};
use crate::apo::{BANDS, LIMIT, Setting};
use crate::theme::{self, draw_text};

const HEIGHT: i32 = 330;
/// Ход бегунка по вертикали.
const TRACK_TOP: i32 = 152;
const TRACK_BOTTOM: i32 = 296;

const PRESETS: [[i8; 10]; 5] = [
    [0; 10],
    [6, 5, 4, 2, 0, 0, 0, 0, 0, 0],
    [-3, -2, -1, 1, 3, 4, 4, 2, 0, -1],
    [0, 0, 0, 0, 0, 1, 2, 4, 5, 6],
    // Шаги в шутерах: меньше гула, чуть больше шорохов.
    [-6, -5, -4, -2, 0, 1, 3, 3, 1, 0],
];

pub(super) struct View {
    id: String,
    name: String,
    /// Полоса, выбранная с клавиатуры.
    band: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Back,
    Switch,
    Preset(usize),
    Band(usize),
}

fn rect(layout: &Layout, left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    layout.rect(0, left, top, right, bottom)
}

fn back(layout: &Layout) -> RECT {
    rect(layout, PADDING, 10, PADDING + 32, 40)
}

fn switch(layout: &Layout) -> RECT {
    rect(layout, WIDTH - 58, 54, WIDTH - 18, 74)
}

fn preset(layout: &Layout, i: usize) -> RECT {
    let left = 16 + i as i32 * 66;
    rect(layout, left, 88, left + 64, 118)
}

fn column(layout: &Layout, i: usize) -> RECT {
    let edge = |i: i32| 16 + i * (WIDTH - 32) / BANDS.len() as i32;
    rect(layout, edge(i as i32), 128, edge(i as i32 + 1), 318)
}

fn target(layout: &Layout, x: i32, y: i32) -> Option<Target> {
    let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if inside(back(layout)) {
        Some(Target::Back)
    } else if inside(switch(layout)) {
        Some(Target::Switch)
    } else if let Some(i) = (0..PRESETS.len()).find(|&i| inside(preset(layout, i))) {
        Some(Target::Preset(i))
    } else {
        (0..BANDS.len())
            .find(|&i| inside(column(layout, i)))
            .map(Target::Band)
    }
}

fn gain_y(layout: &Layout, gain: i8) -> i32 {
    let (top, bottom) = (layout.px(TRACK_TOP), layout.px(TRACK_BOTTOM));
    let share = f32::from(LIMIT - gain) / f32::from(2 * LIMIT);
    top + ((bottom - top) as f32 * share).round() as i32
}

fn gain_at(layout: &Layout, y: i32) -> i8 {
    let (top, bottom) = (layout.px(TRACK_TOP), layout.px(TRACK_BOTTOM));
    let share = ((y - top) as f32 / (bottom - top) as f32).clamp(0.0, 1.0);
    (f32::from(LIMIT) - share * f32::from(2 * LIMIT)).round() as i8
}

impl Popup {
    pub(super) fn open_equalizer(&mut self, i: usize) {
        let device = &self.rows[i].device;
        self.view = Some(View {
            id: device.id.clone(),
            name: device.name.clone(),
            band: None,
        });
        self.layout = Layout {
            dpi: self.layout.dpi,
            headers: vec![],
            rows: vec![],
            height: self.layout.px(HEIGHT),
        };
        self.hover = None;
        self.focus = None;
        self.present();
    }

    pub(super) fn close_equalizer(&mut self) {
        self.view = None;
        self.drag = None;
        self.layout = Layout::new(&directions(&self.rows), self.layout.dpi);
        self.animate();
    }

    fn setting(&self) -> Setting {
        match (&self.apo, &self.view) {
            (Some(apo), Some(view)) => apo.setting(&view.id),
            _ => Setting::default(),
        }
    }

    fn save(&mut self, setting: Setting) -> Result<()> {
        if let (Some(apo), Some(view)) = (&mut self.apo, &self.view) {
            apo.set(&view.id, setting)?;
        }
        self.present();
        Ok(())
    }

    /// Изменение полосы сразу включает эквалайзер.
    fn set_gain(&mut self, band: usize, gain: i8) -> Result<()> {
        let mut setting = self.setting();
        setting.gains[band] = gain.clamp(-LIMIT, LIMIT);
        setting.enabled = true;
        self.save(setting)
    }

    fn switch_equalizer(&mut self) -> Result<()> {
        let mut setting = self.setting();
        setting.enabled = !setting.enabled;
        self.save(setting)
    }

    pub(super) fn equalizer_down(&mut self, x: i32, y: i32) -> Result<()> {
        match target(&self.layout, x, y) {
            Some(Target::Back) => self.close_equalizer(),
            Some(Target::Switch) => self.switch_equalizer()?,
            Some(Target::Preset(i)) => self.save(Setting {
                enabled: true,
                gains: PRESETS[i],
            })?,
            Some(Target::Band(i)) => {
                self.drag = Some(i);
                unsafe { SetCapture(self.hwnd) };
                self.set_gain(i, gain_at(&self.layout, y))?;
            }
            None => {}
        }
        Ok(())
    }

    pub(super) fn equalizer_drag(&mut self, y: i32) -> Result<()> {
        match self.drag {
            Some(band) => self.set_gain(band, gain_at(&self.layout, y)),
            None => Ok(()),
        }
    }

    pub(super) fn equalizer_wheel(&mut self, x: i32, y: i32, notches: f32) -> Result<()> {
        match target(&self.layout, x, y) {
            Some(Target::Band(i)) => {
                let gain = f32::from(self.setting().gains[i]) + notches.signum();
                self.set_gain(i, gain as i8)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn equalizer_key(&mut self, key: u16) -> Result<()> {
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        let last = BANDS.len() - 1;
        let current = view.band;
        if key == VK_BACK.0 {
            self.close_equalizer();
            return Ok(());
        } else if key == VK_RIGHT.0 {
            view.band = Some(current.map_or(0, |i| (i + 1).min(last)));
        } else if key == VK_LEFT.0 {
            view.band = Some(current.map_or(last, |i| i.saturating_sub(1)));
        } else if key == VK_RETURN.0 || key == VK_SPACE.0 {
            self.switch_equalizer()?;
        } else if let Some(i) = current {
            if key == VK_UP.0 {
                self.set_gain(i, self.setting().gains[i] + 1)?;
            } else if key == VK_DOWN.0 {
                self.set_gain(i, self.setting().gains[i] - 1)?;
            }
        }
        self.present();
        Ok(())
    }

    pub(super) fn draw_equalizer(&self, dc: HDC, view: &View) {
        let Self {
            layout,
            theme,
            fonts,
            text,
            ..
        } = self;
        let setting = self.setting();
        let round = layout.px(8);
        let live = if setting.enabled {
            theme.accent
        } else {
            theme.track
        };

        draw_text(
            dc,
            &fonts.icon,
            theme.text,
            back(layout),
            theme::GLYPH_BACK,
            DT_CENTER,
        );
        let title = rect(layout, 48, 10, WIDTH - 16, 40);
        draw_text(
            dc,
            &fonts.text,
            theme.text,
            title,
            &view.name,
            DT_LEFT | DT_END_ELLIPSIS,
        );
        let label = rect(layout, 18, 49, WIDTH - 70, 79);
        draw_text(
            dc,
            &fonts.header,
            theme.secondary,
            label,
            text.equalizer,
            DT_LEFT,
        );

        let toggle = switch(layout);
        let pill = if setting.enabled {
            theme.accent
        } else {
            theme.hover
        };
        card(dc, toggle, pill, live, layout.px(1), layout.px(20));
        let knob = if setting.enabled {
            rect(layout, WIDTH - 42, 56, WIDTH - 20, 72)
        } else {
            rect(layout, WIDTH - 56, 56, WIDTH - 34, 72)
        };
        let knob_color = if setting.enabled {
            theme.background
        } else {
            theme.track
        };
        draw_text(
            dc,
            &fonts.thumb,
            knob_color,
            knob,
            theme::GLYPH_THUMB,
            DT_CENTER,
        );

        let names = [text.flat, text.bass, text.voice, text.treble, text.steps];
        for (i, name) in names.into_iter().enumerate() {
            let chosen = setting.enabled && setting.gains == PRESETS[i];
            let color = if chosen { theme.active } else { theme.hover };
            let border = if chosen { theme.accent } else { color };
            card(dc, preset(layout, i), color, border, layout.px(1), round);
            draw_text(
                dc,
                &fonts.header,
                theme.text,
                preset(layout, i),
                name,
                DT_CENTER,
            );
        }

        let zero = gain_y(layout, 0);
        for (i, band) in BANDS.into_iter().enumerate() {
            let area = column(layout, i);
            let gain = setting.gains[i];
            if view.band == Some(i) {
                card(dc, area, theme.hover, theme.accent, layout.px(1), round);
            }
            let middle = (area.left + area.right) / 2;
            let line = RECT {
                left: middle - layout.px(2),
                right: middle + layout.px(2),
                top: layout.px(TRACK_TOP),
                bottom: layout.px(TRACK_BOTTOM),
            };
            fill(dc, line, theme.track);
            let y = gain_y(layout, gain);
            fill(
                dc,
                RECT {
                    top: y.min(zero),
                    bottom: y.max(zero),
                    ..line
                },
                live,
            );
            let half = layout.px(THUMB) / 2;
            let thumb = RECT {
                top: y - half,
                bottom: y + half,
                ..area
            };
            draw_text(dc, &fonts.thumb, live, thumb, theme::GLYPH_THUMB, DT_CENTER);
            let value = RECT {
                bottom: layout.px(146),
                ..area
            };
            let number = if gain > 0 {
                format!("+{gain}")
            } else {
                gain.to_string()
            };
            draw_text(dc, &fonts.header, theme.text, value, &number, DT_CENTER);
            let frequency = RECT {
                top: layout.px(302),
                ..area
            };
            let label = if band < 1000 {
                band.to_string()
            } else {
                format!("{}k", band / 1000)
            };
            draw_text(
                dc,
                &fonts.header,
                theme.secondary,
                frequency,
                &label,
                DT_CENTER,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_clickable_and_gains_round_trip() {
        for dpi in [96, 120, 144, 192] {
            let layout = Layout {
                dpi,
                headers: vec![],
                rows: vec![],
                height: (HEIGHT * dpi + 48) / 96,
            };
            let center = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let mut controls = vec![
                (back(&layout), Target::Back),
                (switch(&layout), Target::Switch),
            ];
            controls.extend((0..PRESETS.len()).map(|i| (preset(&layout, i), Target::Preset(i))));
            controls.extend((0..BANDS.len()).map(|i| (column(&layout, i), Target::Band(i))));
            for (area, expected) in controls {
                let (x, y) = center(area);
                assert_eq!(target(&layout, x, y), Some(expected));
                assert!(area.bottom <= layout.height);
            }
            for gain in -LIMIT..=LIMIT {
                assert_eq!(gain_at(&layout, gain_y(&layout, gain)), gain);
            }
        }
    }
}
