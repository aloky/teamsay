//! Tray icon: stays while the window is closed (ADR-0006).

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    Open,
    ToggleMute,
    ToggleDeafen,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    mute: MenuItem,
    deafen: MenuItem,
    quit: MenuItem,
    shown: (bool, bool, String),
}

impl Tray {
    pub fn new(muted: bool, deafened: bool, tooltip: &str) -> anyhow::Result<Self> {
        let open = MenuItem::new("Открыть Team Say", true, None);
        let mute = MenuItem::new(mute_text(muted), true, None);
        let deafen = MenuItem::new(deafen_text(deafened), true, None);
        let quit = MenuItem::new("Выход", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &mute,
            &deafen,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click opens the window; the menu is on the right button.
            .with_menu_on_left_click(false)
            .with_tooltip(tooltip)
            .with_icon(tray_icon(muted)?)
            .build()?;
        Ok(Self {
            icon,
            open,
            mute,
            deafen,
            quit,
            shown: (muted, deafened, tooltip.to_owned()),
        })
    }

    pub fn menu_action(&self, e: &MenuEvent) -> Option<TrayAction> {
        let id = e.id();
        if id == self.open.id() {
            Some(TrayAction::Open)
        } else if id == self.mute.id() {
            Some(TrayAction::ToggleMute)
        } else if id == self.deafen.id() {
            Some(TrayAction::ToggleDeafen)
        } else if id == self.quit.id() {
            Some(TrayAction::Quit)
        } else {
            None
        }
    }

    pub fn click_action(e: &TrayIconEvent) -> Option<TrayAction> {
        match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => Some(TrayAction::Open),
            _ => None,
        }
    }

    /// Updates texts, icon and tooltip when the state changed.
    pub fn update(&mut self, muted: bool, deafened: bool, tooltip: &str) {
        if self.shown.0 != muted {
            self.mute.set_text(mute_text(muted));
            if let Ok(i) = tray_icon(muted) {
                let _ = self.icon.set_icon(Some(i));
            }
        }
        if self.shown.1 != deafened {
            self.deafen.set_text(deafen_text(deafened));
        }
        if self.shown.2 != tooltip {
            let _ = self.icon.set_tooltip(Some(tooltip));
        }
        self.shown = (muted, deafened, tooltip.to_owned());
    }
}

fn mute_text(muted: bool) -> &'static str {
    if muted {
        "Включить микрофон"
    } else {
        "Выключить микрофон"
    }
}

fn deafen_text(deafened: bool) -> &'static str {
    if deafened {
        "Включить звук"
    } else {
        "Выключить звук"
    }
}

fn tray_icon(muted: bool) -> anyhow::Result<Icon> {
    let (rgba, size) = icon_rgba(muted, 32);
    Ok(Icon::from_rgba(rgba, size, size)?)
}

/// Round icon with a microphone: lavender, red when the microphone is off. Drawn
/// with signed distances so it needs no image asset and stays sharp at any size.
pub fn icon_rgba(muted: bool, size: u32) -> (Vec<u8>, u32) {
    let (bg, fg) = if muted {
        ([0xFF, 0x62, 0x59], [0xFF, 0xFF, 0xFF])
    } else {
        ([0x9A, 0xA2, 0xFA], [0x0B, 0x0B, 0x0C])
    };
    let s = size as f32 / 32.0;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Pixel centre in the 32×32 design grid.
            let (px, py) = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            let circle = ((px - 16.0).hypot(py - 16.0) - 15.5) * s;
            let capsule = segment(px, py, (16.0, 9.5), (16.0, 14.5)) - 4.0;
            let ring = (px - 16.0).hypot(py - 14.5);
            let arc = if py >= 14.5 {
                (ring - 7.0).abs() - 1.2
            } else {
                f32::MAX
            };
            let stem = segment(px, py, (16.0, 21.5), (16.0, 25.0)) - 1.2;
            let base = segment(px, py, (12.0, 25.0), (20.0, 25.0)) - 1.2;
            let mic = (capsule.min(arc).min(stem).min(base)) * s;
            let bg_a = coverage(circle);
            let fg_a = coverage(mic) * bg_a;
            let mix = |b: u8, f: u8| (b as f32 * (1.0 - fg_a) + f as f32 * fg_a).round() as u8;
            out.extend_from_slice(&[
                mix(bg[0], fg[0]),
                mix(bg[1], fg[1]),
                mix(bg[2], fg[2]),
                (bg_a * 255.0).round() as u8,
            ]);
        }
    }
    (out, size)
}

/// Distance from a point to a line segment.
fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

/// Anti-aliased coverage from a signed distance in pixels.
fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::icon_rgba;

    #[test]
    fn icon_has_transparent_corners_and_opaque_centre() {
        let (rgba, size) = icon_rgba(false, 32);
        assert_eq!(rgba.len(), (size * size * 4) as usize);
        assert_eq!(rgba[3], 0, "corner is transparent");
        let centre = ((16 * size + 16) * 4) as usize;
        assert_eq!(rgba[centre + 3], 255);
    }
}
