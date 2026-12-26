//! Movement between two states of the interface (`docs/design.md` → Motion).

use egui::{Color32, Context, Id, Painter, Pos2, Rect, Ui, Vec2, vec2};

use crate::theme::{c, icon};
use crate::widgets::{Mood, face, shout};

/// Part of the way left that is covered in a second, as a power of e: most of any way is
/// behind after a fifth of a second.
const SPEED: f32 = 14.0;

/// Without movement everything is at its place at once.
pub fn set_calm(ctx: &Context, calm: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("calm"), calm));
}

pub fn is_calm(ctx: &Context) -> bool {
    let calm = ctx.data(|d| d.get_temp(Id::unique("calm")));
    calm.unwrap_or(false)
}

/// One frame closer to `target`; there when nearer than `near`.
fn step(ctx: &Context, at: f32, target: f32, near: f32) -> f32 {
    if is_calm(ctx) {
        return target;
    }
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let next = target + (at - target) * (-SPEED * dt).exp();
    if (next - target).abs() < near {
        return target;
    }
    ctx.request_repaint();
    next
}

/// A value and the frame it was last asked for in.
#[derive(Clone, Copy)]
struct Kept<T> {
    frame: u64,
    at: T,
}

/// The value of the previous frame. None after a pause: what comes anew does not move.
fn before<T: Copy + Send + Sync + 'static>(ctx: &Context, id: Id) -> Option<Kept<T>> {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Kept<T>>(id))
        .filter(|k| k.frame + 1 >= frame)
}

/// Follows `target`, slower the closer it is.
pub fn glide(ctx: &Context, id: Id, target: f32, near: f32) -> f32 {
    let frame = ctx.cumulative_frame_nr();
    let at = match before::<f32>(ctx, id) {
        Some(k) if k.frame == frame => k.at,
        Some(k) => step(ctx, k.at, target, near),
        None => target,
    };
    ctx.data_mut(|d| d.insert_temp(id, Kept { frame, at }));
    at
}

/// How often to draw while somebody talks.
const VOICE_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// Follows the loudness of a voice, quickly up and slowly down, and says how far the character
/// is shaken out of its place, as a part of its size.
pub fn voice(ctx: &Context, id: Id, target: f32) -> (f32, Vec2) {
    let frame = ctx.cumulative_frame_nr();
    let time = ctx.input(|i| i.time);
    let (at, then) = before::<(f32, f64)>(ctx, id).map_or((0.0, time), |k| k.at);
    let speed = if target > at { 16.0 } else { 6.0 };
    let dt = (time - then).clamp(0.0, 0.1) as f32;
    let mut now = target + (at - target) * (-speed * dt).exp();
    if target == 0.0 && now < 0.02 {
        now = 0.0;
    }
    let at = (now, time);
    ctx.data_mut(|d| d.insert_temp(id, Kept { frame, at }));
    if now > 0.0 || target > 0.0 {
        ctx.request_repaint_after(VOICE_FRAME);
    }
    let shake = if is_calm(ctx) {
        0.0
    } else {
        0.045 * shout(now)
    };
    let t = time as f32 % 1000.0;
    (now, shake * vec2((t * 71.0).sin(), (t * 97.0).cos()))
}

/// How long one character takes to become another one, in seconds.
const CHANGE: f32 = 0.4;
/// The part of it in which the old one shrinks.
const SHRINK: f32 = 0.35;

/// The size of the character while it changes: down to nothing, then a little over 1 and back.
fn change_size(done: f32) -> f32 {
    if done < SHRINK {
        return 1.0 - (done / SHRINK).powi(2);
    }
    let left = (done - SHRINK) / (1.0 - SHRINK) - 1.0;
    1.0 + 2.7 * left.powi(3) + 1.7 * left.powi(2)
}

/// Which character to draw where `face` belongs, and how big: the old one shrinks before the
/// new one jumps out.
pub fn changing(ctx: &Context, id: Id, face: u32) -> (u32, f32) {
    let frame = ctx.cumulative_frame_nr();
    // The old one, the new one and how much of the way is done.
    let (mut old, mut new, mut done) =
        before::<(u32, u32, f32)>(ctx, id).map_or((face, face, 1.0), |k| k.at);
    if new != face {
        if done >= SHRINK {
            // From the size it has now.
            let size = change_size(done).min(1.0);
            (old, done) = (new, SHRINK * (1.0 - size).sqrt());
        }
        new = face;
    }
    if done < 1.0 {
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        done = if is_calm(ctx) {
            1.0
        } else {
            (done + dt / CHANGE).min(1.0)
        };
        ctx.request_repaint();
    }
    let at = (old, new, done);
    ctx.data_mut(|d| d.insert_temp(id, Kept { frame, at }));
    (if done < SHRINK { old } else { new }, change_size(done))
}

/// Grows from 0 to 1 after `screen` has changed. The sign is the side the new screen comes
/// from: positive (the right) for a higher number.
pub fn entering(ctx: &Context, screen: u8) -> (f32, f32) {
    let id = Id::unique("screen");
    // The screen, the side and how much of it is there.
    let (at, side, there) = ctx
        .data(|d| d.get_temp::<(u8, f32, f32)>(id))
        .unwrap_or((screen, 0.0, 1.0));
    let now = if at == screen {
        (screen, side, step(ctx, there, 1.0, 0.02))
    } else {
        ctx.request_repaint();
        let side = if screen > at { 1.0 } else { -1.0 };
        // Calm: shown as a whole at once.
        (screen, side, step(ctx, 0.0, 1.0, 0.02))
    };
    ctx.data_mut(|d| d.insert_temp(id, now));
    (now.1, now.2)
}

/// A person's character that is about to be drawn.
struct Placed {
    user: u32,
    mood: Mood,
    centre: Pos2,
    d: f32,
    /// Set apart from the neighbour it covers.
    rim: bool,
    signs: Vec<(Vec2, &'static str, Color32)>,
}

/// The characters of all rooms. They are drawn above the rooms, so that a person who goes
/// to another room moves there instead of vanishing here and appearing there.
pub struct Faces {
    all: Vec<Placed>,
}

impl Faces {
    pub fn new() -> Self {
        Self { all: Vec::new() }
    }

    pub fn put(&mut self, user: u32, mood: Mood, centre: Pos2, d: f32, rim: bool) {
        self.all.push(Placed {
            user,
            mood,
            centre,
            d,
            rim,
            signs: Vec::new(),
        });
    }

    /// Adds a sign to the last one.
    pub fn sign(&mut self, at: Vec2, glyph: &'static str, color: Color32) {
        if let Some(p) = self.all.last_mut() {
            p.signs.push((at, glyph, color));
        }
    }

    /// `list`: where the rooms are; with it the characters scroll.
    pub fn draw(mut self, ui: &Ui, list: Rect) {
        let ctx = ui.ctx();
        let frame = ctx.cumulative_frame_nr();
        // Another width puts everything elsewhere at once.
        let whole = Id::unique("faces");
        let here = before::<f32>(ctx, whole).is_some_and(|k| k.at == list.width());
        let at = list.width();
        ctx.data_mut(|d| d.insert_temp(whole, Kept { frame, at }));
        let mut moving = Vec::new();
        for (i, p) in self.all.iter_mut().enumerate() {
            let id = whole.with(p.user);
            let target = p.centre - list.min;
            let (from, d) = match before::<(Vec2, f32)>(ctx, id) {
                Some(k) if here => k.at,
                // Somebody new grows out of nothing.
                _ if here => (target, 0.0),
                _ => (target, p.d),
            };
            let now = vec2(
                step(ctx, from.x, target.x, 0.3),
                step(ctx, from.y, target.y, 0.3),
            );
            let d = step(ctx, d, p.d, 0.3);
            let at = (now, d);
            ctx.data_mut(|d| d.insert_temp(id, Kept { frame, at }));
            if (now - target).length() > 8.0 {
                moving.push(i);
            }
            let face = p.mood.face.unwrap_or(p.user);
            let (face, size) = changing(ctx, id.with("face"), face);
            p.mood.face = Some(face);
            let (loud, shake) = voice(ctx, id.with("voice"), p.mood.voice);
            p.mood.voice = loud;
            let now = now + shake * d;
            (p.centre, p.d) = (list.min + now, d * size);
        }
        let painter = ui.painter();
        for (i, p) in self.all.iter().enumerate() {
            if !moving.contains(&i) {
                p.draw(painter);
            }
        }
        // Above those who stay.
        for i in moving {
            self.all[i].draw(painter);
        }
    }
}

impl Placed {
    fn draw(&self, painter: &Painter) {
        if self.d < 1.0 {
            return;
        }
        if self.rim {
            painter.circle_filled(self.centre, self.d / 2.0 + 1.0, c::SECTION);
        }
        face(painter, self.centre, self.d, self.user, self.mood);
        for &(at, glyph, color) in &self.signs {
            let at = self.centre + at;
            painter.circle_filled(at, 9.5, c::SECTION);
            painter.circle_filled(at, 8.0, c::CONTROL);
            painter.text(
                at,
                egui::Align2::CENTER_CENTER,
                glyph,
                icon(glyph, 10.0),
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value in every frame of 1/60 s, asked for in those that `asks` says.
    fn values(calm: bool, target: impl Fn(u32) -> f32, asks: impl Fn(u32) -> bool) -> Vec<f32> {
        let ctx = Context::default();
        set_calm(&ctx, calm);
        let mut all = Vec::new();
        for i in 0..60 {
            let input = egui::RawInput {
                time: Some(f64::from(i) / 60.0),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if asks(i) {
                    all.push(glide(ui.ctx(), Id::unique("x"), target(i), 0.3));
                }
            });
            out.textures_delta.clear();
        }
        all
    }

    #[test]
    fn a_value_moves_to_its_target_and_stops_there() {
        let v = values(false, |i| if i < 5 { 0.0 } else { 100.0 }, |_| true);
        assert_eq!(v[..5], [0.0; 5]);
        assert!(v[5] > 0.0 && v[5] < 50.0, "{}", v[5]);
        assert!(v.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(v[40], 100.0);
    }

    #[test]
    fn a_voice_glows_shakes_when_shouting_and_ends() {
        let ctx = Context::default();
        let mut seen = Vec::new();
        for i in 0..150 {
            let input = egui::RawInput {
                time: Some(f64::from(i) / 30.0),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let target = [0.5, 1.0, 0.0][i as usize / 50];
                seen.push(voice(ui.ctx(), Id::unique("x"), target));
            });
            out.textures_delta.clear();
        }
        assert!((seen[45].0 - 0.5).abs() < 0.01 && seen[45].1 == Vec2::ZERO);
        assert!(seen[95].0 > 0.99);
        assert!(seen[90..99].iter().any(|(_, shake)| shake.length() > 0.02));
        assert!(seen[105].0 > 0.1, "it fades: {}", seen[105].0);
        assert_eq!(seen[149], (0.0, Vec2::ZERO));
    }

    #[test]
    fn a_character_shrinks_before_the_next_one_jumps_out() {
        let ctx = Context::default();
        let mut seen = Vec::new();
        for i in 0..60 {
            let input = egui::RawInput {
                time: Some(f64::from(i) / 60.0),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let face = if i < 5 { 1 } else { 2 };
                seen.push(changing(ui.ctx(), Id::unique("x"), face));
            });
            out.textures_delta.clear();
        }
        assert_eq!(seen[4], (1, 1.0));
        let turn = seen.iter().position(|(face, _)| *face == 2).unwrap();
        assert!(seen[5..turn].windows(2).all(|w| w[0].1 > w[1].1));
        assert!(turn > 6 && seen[turn].1 < 0.5, "{turn}: {}", seen[turn].1);
        assert!(seen.iter().any(|(_, size)| *size > 1.02));
        assert_eq!(seen[59], (2, 1.0));
    }

    #[test]
    fn nothing_moves_after_a_pause_or_when_calm() {
        let target = |i| if i < 5 { 0.0 } else { 100.0 };
        let v = values(false, target, |i| !(4..8).contains(&i));
        assert_eq!(v[4], 100.0);
        assert_eq!(values(true, target, |_| true)[5], 100.0);
    }
}
