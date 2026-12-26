//! Tray icon: stays while the window is closed (ADR-0006).

use crate::lang::{self, Lang, tr};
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
    language: Lang,
}

impl Tray {
    pub fn new(muted: bool, deafened: bool, tooltip: &str) -> anyhow::Result<Self> {
        let open = MenuItem::new(open_text(), true, None);
        let mute = MenuItem::new(mute_text(muted), true, None);
        let deafen = MenuItem::new(deafen_text(deafened), true, None);
        let quit = MenuItem::new(quit_text(), true, None);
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
            language: lang::get(),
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
        let translate = self.language != lang::get();
        if translate {
            self.language = lang::get();
            self.open.set_text(open_text());
            self.quit.set_text(quit_text());
        }
        if self.shown.0 != muted || translate {
            self.mute.set_text(mute_text(muted));
            if let Ok(i) = tray_icon(muted) {
                let _ = self.icon.set_icon(Some(i));
            }
        }
        if self.shown.1 != deafened || translate {
            self.deafen.set_text(deafen_text(deafened));
        }
        if self.shown.2 != tooltip {
            let _ = self.icon.set_tooltip(Some(tooltip));
        }
        self.shown = (muted, deafened, tooltip.to_owned());
    }
}

fn open_text() -> &'static str {
    tr("Open TeamSay", "Открыть TeamSay")
}

fn quit_text() -> &'static str {
    tr("Quit TeamSay", "Закрыть TeamSay")
}

fn mute_text(muted: bool) -> &'static str {
    if muted {
        tr("Unmute microphone", "Включить микрофон")
    } else {
        tr("Mute microphone", "Выключить микрофон")
    }
}

fn deafen_text(deafened: bool) -> &'static str {
    if deafened {
        tr("Turn sound on", "Включить звук")
    } else {
        tr("Turn sound and microphone off", "Выключить звук и микрофон")
    }
}

fn tray_icon(muted: bool) -> anyhow::Result<Icon> {
    let (rgba, size) = icon_rgba(muted, 32);
    Ok(Icon::from_rgba(rgba, size, size)?)
}

/// The logo's mark (`assets/logo/mark.svg`): a black character with an orange shadow, itself
/// red when the microphone is off. Drawn with distances so it needs no image asset and
/// stays sharp at any size.
pub fn icon_rgba(muted: bool, size: u32) -> (Vec<u8>, u32) {
    let (back, front): ([f32; 3], [f32; 3]) = if muted {
        ([255.0, 170.0, 160.0], [226.0, 32.0, 40.0])
    } else {
        ([255.0, 106.0, 0.0], [14.0, 14.0, 14.0])
    };
    let scale = size as f32 / 120.0;
    let (sin, cos) = 6f32.to_radians().sin_cos();
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Pixel centre in the 120×120 design grid.
            let u = (x as f32 + 0.5) / scale;
            let v = (y as f32 + 0.5) / scale;
            let behind = coverage(blob(u - 64.0, v - 59.0, 48.0, (3.0, 2.4), (5.0, 5.5)) * scale);
            let front_edge = blob(u - 56.0, v - 61.0, 45.0, (1.5, 0.4), (2.2, 1.2));
            let body = coverage(front_edge * scale);
            // A thin rim, so that the black body stands out on a black taskbar.
            let rim = coverage((front_edge - 3.0) * scale);
            // The eyes are turned by 6° around (57, 57).
            let (dx, dy) = (u - 57.0, v - 57.0);
            let (ex, ey) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let eye = rounded_rect(ex.abs(), ey, (11.0, 0.0), (6.0, 14.0), 6.0);
            let white = coverage(eye * scale);
            for (b, f) in back.into_iter().zip(front) {
                let c = b + (f - b) * body;
                out.push((c + (255.0 - c) * white).round() as u8);
            }
            out.push((behind.max(rim) * 255.0).round() as u8);
        }
    }
    (out, size)
}

/// Distance from a point to a round shape whose radius changes with the angle: two and
/// three soft corners, each given by its height and direction. Near enough for drawing.
fn blob(x: f32, y: f32, radius: f32, two: (f32, f32), three: (f32, f32)) -> f32 {
    let angle = y.atan2(x);
    let edge =
        radius + two.0 * (2.0 * angle - two.1).cos() + three.0 * (3.0 * angle - three.1).cos();
    x.hypot(y) - edge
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
