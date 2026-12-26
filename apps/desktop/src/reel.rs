//! Choosing an avatar: an endless row of them that is dragged, clicked, turned with the wheel or
//! the arrow keys, and sent spinning by a button.

use std::hash::{BuildHasher, RandomState};

use egui::{Color32, CursorIcon, Event, EventFilter, Key, MouseWheelUnit, Rect, Sense, Ui};
use egui::{pos2, vec2};

use crate::motion::is_calm;
use crate::widgets::{Mood, face, face_of_shape};

const HEIGHT: f32 = 100.0;
/// Sizes of the chosen one, of its neighbours and of those further away.
const SIZES: [f32; 3] = [88.0, 54.0, 42.0];
/// From the chosen one to its neighbour and from there on to the next.
const FIRST_STEP: f32 = 84.0;
const STEP: f32 = 62.0;

/// The row on its way to a place.
#[derive(Clone, Copy)]
struct Flight {
    from: f32,
    start: f64,
    lasts: f32,
}

/// The one at place 0 is that of the user, the others are random, but stay the same while the
/// row exists.
pub struct Reel {
    own: u32,
    seed: RandomState,
    /// The place in the middle. In between while the row moves.
    at: f32,
    /// The chosen one: where the row stands or stops.
    chosen: i32,
    flight: Option<Flight>,
    /// Turned with the wheel, less than one place.
    turned: f32,
}

impl Reel {
    pub fn new(own: u32) -> Self {
        Self {
            own,
            seed: RandomState::new(),
            at: 0.0,
            chosen: 0,
            flight: None,
            turned: 0.0,
        }
    }

    /// For somebody who has no character yet.
    pub fn random() -> Self {
        Self::new(RandomState::new().hash_one(0) as u32)
    }

    /// The character at a place.
    fn face_at(&self, place: i32) -> u32 {
        if place == 0 {
            return self.own;
        }
        // Neighbours differ in shape, and twenty in a row have all of them.
        let shape = place
            .wrapping_mul(7)
            .wrapping_add(self.seed.hash_one(0) as u8 as i32);
        face_of_shape(self.seed.hash_one(place) as u32, shape)
    }

    /// The chosen character.
    pub fn face(&self) -> u32 {
        self.face_at(self.chosen)
    }

    /// It has stopped at the chosen one.
    pub fn rests(&self) -> bool {
        self.flight.is_none()
    }

    fn go(&mut self, ui: &Ui, place: i32, lasts: f32) {
        self.chosen = place;
        self.flight = Some(Flight {
            from: self.at,
            start: ui.input(|i| i.time),
            lasts,
        });
        ui.ctx().request_repaint();
    }

    /// Turns the row until it stops at a random one.
    pub fn spin(&mut self, ui: &Ui) {
        let places = 12 + (RandomState::new().hash_one(0) % 13) as i32;
        self.go(ui, self.chosen + places, 1.3);
    }

    /// `behind`: the colour the row fades into.
    pub fn show(&mut self, ui: &mut Ui, behind: Color32) {
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click_and_drag());
        let resp = resp.on_hover_and_drag_cursor(CursorIcon::Grab);
        let middle = rect.center();
        if resp.dragged() {
            self.at -= resp.drag_delta().x / STEP;
            self.chosen = self.at.round() as i32;
            self.flight = None;
        } else if resp.drag_stopped() {
            // A quick swipe goes on a little.
            let speed = ui.input(|i| i.pointer.velocity().x) / STEP;
            let on = (self.at - speed * 0.15).clamp(self.at - 6.0, self.at + 6.0);
            self.go(ui, on.round() as i32, 0.4);
        } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
            resp.request_focus();
            let near = self.at.round() as i32;
            let far = |place: &i32| (middle.x + away(*place as f32 - self.at) - pos.x).abs();
            let hit = (near - 4..=near + 4).min_by(|a, b| far(a).total_cmp(&far(b)));
            self.go(ui, hit.unwrap_or(near), 0.4);
        }
        let mut by = 0;
        if resp.hovered() {
            self.turned += ui.input(|i| {
                let turns = i.events.iter().map(|e| match e {
                    Event::MouseWheel { unit, delta, .. } => {
                        let part = match unit {
                            MouseWheelUnit::Point => 1.0 / STEP,
                            _ => 1.0,
                        };
                        -(delta.x + delta.y) * part
                    }
                    _ => 0.0,
                });
                turns.sum::<f32>()
            });
            by = self.turned.trunc() as i32;
            self.turned -= by as f32;
        }
        if resp.has_focus() {
            let arrows = EventFilter {
                horizontal_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, arrows));
            by += ui.input(|i| {
                i.num_presses(Key::ArrowRight) as i32 - i.num_presses(Key::ArrowLeft) as i32
            });
        }
        if by != 0 {
            self.go(ui, self.chosen + by, 0.35);
        }
        self.fly(ui);
        self.draw(ui, rect, behind);
    }

    /// Fast at first, then slower and slower.
    fn fly(&mut self, ui: &Ui) {
        let Some(f) = self.flight else {
            return;
        };
        let target = self.chosen as f32;
        let done = ((ui.input(|i| i.time) - f.start) as f32 / f.lasts).clamp(0.0, 1.0);
        if done >= 1.0 || is_calm(ui.ctx()) {
            self.at = target;
            self.flight = None;
        } else {
            self.at = target + (f.from - target) * (1.0 - done).powi(4);
            ui.ctx().request_repaint();
        }
    }

    fn draw(&self, ui: &Ui, rect: Rect, behind: Color32) {
        // Up to the edges of the sheet.
        let rect = rect.expand2(vec2(14.0, 0.0));
        let p = ui
            .painter()
            .with_clip_rect(rect.intersect(ui.clip_rect().expand(14.0)));
        let near = self.at.round() as i32;
        for place in near - 5..=near + 5 {
            let from = place as f32 - self.at;
            let centre = rect.center() + vec2(away(from), 0.0);
            if (centre.x - rect.center().x).abs() > rect.width() / 2.0 + SIZES[2] {
                continue;
            }
            let mood = Mood {
                face: Some(self.face_at(place)),
                ..Mood::default()
            };
            face(&p, centre, size(from), 0, mood);
        }
        // The row comes out of the dark and goes back into it.
        let soft = rect.width() * 0.3;
        for (edge, inner) in [
            (rect.left(), rect.left() + soft),
            (rect.right(), rect.right() - soft),
        ] {
            let mut mesh = egui::Mesh::default();
            for (x, color) in [(edge, behind), (inner, Color32::TRANSPARENT)] {
                for y in [rect.top(), rect.bottom()] {
                    mesh.colored_vertex(pos2(x, y), color);
                }
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 2, 3);
            p.add(mesh);
        }
    }
}

/// How far from the middle somebody is who stands `from` places away.
fn away(from: f32) -> f32 {
    let far = from.abs();
    (far.min(1.0) * FIRST_STEP + (far - 1.0).max(0.0) * STEP) * from.signum()
}

fn size(from: f32) -> f32 {
    let far = from.abs();
    let [big, middle, small] = SIZES;
    if far < 1.0 {
        big + (middle - big) * far
    } else {
        middle + (small - middle) * (far - 1.0).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_keeps_its_characters_and_neighbours_differ() {
        let reel = Reel::new(3);
        assert_eq!(reel.face(), 3);
        for place in 1..60 {
            assert_eq!(reel.face_at(place), reel.face_at(place));
            assert_ne!(reel.face_at(place), reel.face_at(place + 1));
        }
    }

    #[test]
    fn a_place_further_away_is_further_out_and_smaller() {
        for i in -30..30 {
            let (a, b) = (i as f32 / 10.0, (i + 1) as f32 / 10.0);
            assert!(away(a) < away(b));
            assert!(size(a.abs().max(b.abs())) <= size(a.abs().min(b.abs())));
        }
    }
}
