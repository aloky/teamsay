//! Push-to-talk by polling the key state every 5 ms.
//!
//! Polling needs no keyboard hook and no focus, so it works while a game has the
//! foreground on Windows. macOS lets a program see keys only with the Accessibility
//! permission. Wayland (no global key state) needs its own handling later (PRD §6).

use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use device_query::{DeviceQuery, DeviceState, Keycode};

use crate::pipeline::Gate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttKey {
    Key(Keycode),
    /// Mouse button 1..=5 (4 and 5 are the side buttons).
    Mouse(usize),
}

impl FromStr for PttKey {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some(n) = s.strip_prefix("Mouse") {
            return match n.parse::<usize>() {
                Ok(n @ 1..=5) => Ok(Self::Mouse(n)),
                _ => Err(format!("unknown mouse button {s:?}; use Mouse1..Mouse5")),
            };
        }
        Keycode::from_str(s).map(Self::Key).map_err(|_| {
            format!("unknown key {s:?}; examples: CapsLock, LAlt, LControl, Grave, F13, V, Mouse4")
        })
    }
}

impl std::fmt::Display for PttKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key(k) => write!(f, "{k}"),
            Self::Mouse(n) => write!(f, "Mouse{n}"),
        }
    }
}

/// Mirrors the key state into `gate.ptt` until `stop` is set.
pub fn spawn(key: PttKey, gate: Arc<Gate>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("ptt".into())
        .spawn(move || {
            let Some(state) = device_state(&stop) else {
                return;
            };
            while !stop.load(Ordering::Relaxed) {
                let down = match key {
                    PttKey::Key(k) => state.get_keys().contains(&k),
                    PttKey::Mouse(n) => state
                        .get_mouse()
                        .button_pressed
                        .get(n)
                        .copied()
                        .unwrap_or(false),
                };
                gate.ptt.store(down, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(5));
            }
            gate.ptt.store(false, Ordering::Relaxed);
        })
        .expect("spawn ptt thread")
}

#[cfg(not(target_os = "macos"))]
fn device_state(_stop: &AtomicBool) -> Option<DeviceState> {
    Some(DeviceState::new())
}

/// Asks for the Accessibility permission once and waits until the user gives it.
/// `None` if stopped before. (`DeviceState::new` would panic without it.)
#[cfg(target_os = "macos")]
fn device_state(stop: &AtomicBool) -> Option<DeviceState> {
    use macos_accessibility_client::accessibility::application_is_trusted;
    let mut state = DeviceState::checked_new();
    while state.is_none() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
        if application_is_trusted() {
            state = DeviceState::checked_new();
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_mouse_buttons() {
        assert!(matches!(
            "CapsLock".parse(),
            Ok(PttKey::Key(Keycode::CapsLock))
        ));
        assert!(matches!("Mouse4".parse(), Ok(PttKey::Mouse(4))));
        assert!("Mouse9".parse::<PttKey>().is_err());
        assert!("Nope".parse::<PttKey>().is_err());
    }
}
