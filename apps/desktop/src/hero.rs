//! The top of the start screen: the logo, alive, among a few characters who talk in turn.

use std::f32::consts::{PI, TAU};

use egui::{Color32, Context, Id, Painter, Pos2, Rect, Sense, Ui, Vec2, vec2};

use crate::motion::{flow, is_calm};
use crate::theme::c;
use crate::widgets::{Mood, Wave, face, face_of_shape, smooth};

/// How often to draw; slow movements need no more.
const FRAME: std::time::Duration = std::time::Duration::from_millis(33);
/// How long one of the characters talks, in seconds.
const TURN: f32 = 2.6;
/// How long the logo hops after a click, in seconds.
const HOP: f32 = 0.7;

/// Where the characters are, in halves of the free width and of the height, and how big
/// compared with the logo.
const PALS: [(f32, f32, f32); 4] = [
    (-0.80, 0.42, 0.44),
    (0.62, -0.50, 0.36),
    (-0.58, -0.52, 0.34),
    (0.82, 0.38, 0.42),
];
/// Cat, ghost, star and bear.
const SHAPES: [i32; 4] = [4, 6, 13, 8];

/// Returns where it is. `own`: the character of the user, one of those around the logo. `busy`: connecting.
pub fn hero(ui: &mut Ui, height: f32, own: Option<u32>, busy: bool) -> Rect {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let ctx = ui.ctx().clone();
    let p = ui.painter();
    let d = height * 0.66;
    let t = flow(&ctx);
    for (i, (x, y, size)) in PALS.into_iter().enumerate() {
        let part = i as f32 * 1.7;
        let bob = vec2((0.7 * t + part).sin() * 2.0, (1.1 * t + part).sin() * 3.0);
        let at = rect.center() + vec2(x * rect.width().min(380.0), y * height) / 2.0 + bob;
        let chosen = face_of_shape(i as u32 * 977 + 140, SHAPES[i]);
        let mood = Mood {
            face: Some(own.filter(|_| i == 0).unwrap_or(chosen)),
            voice: talk(t, i),
            muted: open(t + part * 2.3) < 0.5,
        };
        face(p, at, d * size, i as u32, mood);
    }
    let hop = hop(&ctx, resp.id, resp.clicked());
    let look = match ctx.input(|i| i.pointer.hover_pos()) {
        _ if is_calm(&ctx) => Vec2::ZERO,
        Some(at) => {
            let way = at - rect.center();
            way / way.length().max(60.0)
        }
        None => vec2((0.6 * t).sin(), 0.4 * (0.9 * t).sin()),
    };
    let lively = if busy || resp.hovered() { 1.0 } else { 0.55 };
    mark(p, rect.center(), d, t, lively, look, hop);
    // Nobody looks at a window in the background.
    if !is_calm(&ctx) && ctx.input(|i| i.focused) {
        ctx.request_repaint_after(FRAME);
    }
    rect
}

/// How far the hop after a click is, from 0 to 1; 0 as well when there is none.
fn hop(ctx: &Context, id: Id, clicked: bool) -> f32 {
    let now = ctx.input(|i| i.time);
    if clicked && !is_calm(ctx) {
        ctx.data_mut(|d| d.insert_temp(id, now));
    }
    let start = ctx.data(|d| d.get_temp::<f64>(id));
    let done = start.map_or(1.0, |start| (now - start) as f32 / HOP);
    if done >= 1.0 {
        return 0.0;
    }
    ctx.request_repaint();
    done
}

/// How loud a character is: they take turns, and nobody talks at the start.
fn talk(t: f32, who: usize) -> f32 {
    let turn = (t / TURN) as usize;
    if turn == 0 || turn * 3 % PALS.len() != who {
        return 0.0;
    }
    let part = t / TURN % 1.0;
    let words = 0.6 + 0.4 * (11.0 * t).sin() * (4.3 * t).cos();
    (part * PI).sin() * words
}

/// How far the eyes are open: they blink once in a while, now and then twice.
fn open(t: f32) -> f32 {
    const EVERY: f32 = 3.7;
    const BLINK: f32 = 0.18;
    let twice = (t / EVERY) as u32 % 3 == 1;
    let at = t % EVERY - 2.0;
    let blink = |from: f32| {
        let part = (at - from) / BLINK;
        if (0.0..=1.0).contains(&part) {
            (part * PI).sin()
        } else {
            0.0
        }
    };
    1.0 - blink(0.0).max(if twice { blink(0.3) } else { 0.0 })
}

/// The logo's mark (`assets/logo/mark.svg`) in movement. Lengths are those of its 120 units.
fn mark(p: &Painter, centre: Pos2, d: f32, t: f32, lively: f32, look: Vec2, hop: f32) {
    let calm = t == 0.0;
    // Up and down, and wider when it lands.
    let up = (hop * PI).sin() * 16.0;
    let flat = (hop * TAU * 1.5).sin() * 0.09 * (1.0 - hop);
    let stretch = vec2(1.0 + flat, 1.0 - flat);
    let unit = d / 120.0;
    let bob = if calm { 0.0 } else { 1.5 * (1.4 * t).sin() };
    let place = |at: Vec2| centre + (at * stretch + vec2(0.0, bob - up)) * unit;
    let blob = |middle: Vec2, radius: f32, two: (f32, f32), three: (f32, f32), wave: Wave| {
        let points: Vec<_> = (0..72)
            .map(|i| {
                let a = i as f32 / 72.0 * TAU;
                let edge =
                    radius + two.0 * (2.0 * a - two.1).cos() + three.0 * (3.0 * a - three.1).cos();
                place(middle + wave.moved(Vec2::angled(a) * edge))
            })
            .collect();
        points
    };
    let wave = |strength: f32, time: f32| Wave {
        time,
        strength: if calm { 0.0 } else { strength },
    };
    let draw = |points: &[Pos2], color: Color32| {
        p.add(smooth(points, color, p.pixels_per_point()));
    };
    let behind = wave(lively, t);
    draw(
        &blob(vec2(4.0, -1.0), 48.0, (3.0, 2.4), (5.0, 5.5), behind),
        c::ACCENT,
    );
    // The front with its thin rim.
    let front = wave(0.3 * lively, t + 9.0);
    let middle = vec2(-4.0, 1.0);
    for (radius, color) in [(48.0, c::ACCENT), (45.0, c::BG)] {
        draw(&blob(middle, radius, (1.5, 0.4), (2.2, 1.2), front), color);
    }
    let half = 2.5 + 11.5 * open(t);
    let tilt = egui::emath::Rot2::from_angle(6f32.to_radians());
    for side in [-1.0, 1.0] {
        let round = half.min(6.0);
        let eye: Vec<_> = (0..32)
            .map(|i| {
                let way = Vec2::angled((i as f32 + 0.5) / 32.0 * TAU);
                let corner = vec2(
                    (6.0 - round) * way.x.signum(),
                    (half - round) * way.y.signum(),
                );
                let at = vec2(side * 11.0, 0.0) + corner + way * round;
                place(vec2(-3.0, -3.0) + tilt * at + look * vec2(8.0, 7.0))
            })
            .collect();
        draw(&eye, c::TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_character_talks_at_a_time_and_each_gets_a_turn() {
        assert!((0..PALS.len()).all(|who| talk(0.0, who) == 0.0));
        let mut heard = [false; PALS.len()];
        for i in 0..600 {
            let t = i as f32 / 30.0;
            let loud: Vec<_> = (0..PALS.len()).filter(|&who| talk(t, who) > 0.0).collect();
            assert!(loud.len() <= 1, "{t}: {loud:?}");
            for who in loud {
                assert!(talk(t, who) <= 1.0);
                heard[who] = true;
            }
        }
        assert_eq!(heard, [true; PALS.len()]);
    }

    #[test]
    fn the_eyes_are_mostly_open_and_blink() {
        assert_eq!(open(0.0), 1.0);
        let all: Vec<_> = (0..1200).map(|i| open(i as f32 / 60.0)).collect();
        assert!(all.iter().all(|o| (0.0..=1.0).contains(o)));
        assert!(all.iter().any(|o| *o < 0.1));
        assert!(all.iter().filter(|o| **o == 1.0).count() > 1000);
    }

    #[test]
    fn it_moves_only_while_somebody_may_look() {
        let delay = |focused: bool, calm: bool| {
            let ctx = Context::default();
            crate::motion::set_calm(&ctx, calm);
            let mut delay = std::time::Duration::ZERO;
            for i in 0..5 {
                let input = egui::RawInput {
                    time: Some(f64::from(i)),
                    focused,
                    ..egui::RawInput::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    hero(ui, 150.0, None, false);
                });
                out.textures_delta.clear();
                delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            delay
        };
        assert!(delay(true, false) <= FRAME);
        assert_eq!(delay(false, false), std::time::Duration::MAX);
        assert_eq!(delay(true, true), std::time::Duration::MAX);
    }
}
