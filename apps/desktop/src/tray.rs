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

/// The logo's mark (`assets/logo/mark.svg`): lavender, red when the microphone is off.
/// Drawn with signed distances so it needs no image asset and stays sharp at any size.
pub fn icon_rgba(muted: bool, size: u32) -> (Vec<u8>, u32) {
    let body = if muted {
        [0xFF, 0x62, 0x59]
    } else {
        [0x9A, 0xA2, 0xFA]
    };
    let eyes = [0x0B, 0x0B, 0x0C];
    // The transform in the SVG, inverted: skewed by 8° and scaled about the centre.
    let slant = 8f32.to_radians().tan();
    let zoom = 1.12;
    let px_per_unit = size as f32 / 120.0;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Pixel centre from the middle of the 120×120 design grid.
            let dx = (x as f32 + 0.5) / px_per_unit - 60.0;
            let dy = (y as f32 + 0.5) / px_per_unit - 60.0;
            let (u, v) = ((dx + slant * dy) / zoom + 60.0, dy / zoom + 51.25);
            let capsule = rounded_rect(u, v, (60.0, 42.0), (27.0, 38.0), 25.0);
            let cradle = if v >= 53.0 {
                ((u - 60.0).hypot(v - 53.0) - 41.0).abs()
            } else {
                // Its two ends, straight and with round caps.
                ((u - 60.0).abs() - 41.0).hypot((50.0 - v).max(0.0))
            } - 4.5;
            let eye = rounded_rect((u - 60.0).abs(), v, (11.0, 37.5), (6.0, 9.5), 4.5);
            let scale = zoom * px_per_unit;
            let alpha = coverage(capsule.min(cradle) * scale);
            let dark = coverage(eye * scale);
            let mix = |b: u8, e: u8| (b as f32 * (1.0 - dark) + e as f32 * dark).round() as u8;
            out.extend_from_slice(&[
                mix(body[0], eyes[0]),
                mix(body[1], eyes[1]),
                mix(body[2], eyes[2]),
                (alpha * 255.0).round() as u8,
            ]);
        }
    }
    (out, size)
}

/// Distance from a point to a rectangle with rounded corners, given by its centre,
/// half its size and the corner radius.
fn rounded_rect(x: f32, y: f32, centre: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let qx = (x - centre.0).abs() - half.0 + radius;
    let qy = (y - centre.1).abs() - half.1 + radius;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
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
