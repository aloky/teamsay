//! Components of the interface (`docs/design.md` → Components).

use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Key, Layout, Margin, Modal, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, Vec2, vec2,
};

use crate::lang::tr;
use crate::motion::{Faces, changing, glide, voice};
use crate::theme::{c, icon, regular, semibold, size};

fn clickable(r: Response) -> Response {
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// Colours of a raised button: its face, the face under the pointer, the side below and
/// what is written on it.
#[derive(Clone, Copy)]
struct Paint {
    face: Color32,
    hover: Color32,
    side: Color32,
    text: Color32,
}

impl Paint {
    /// Between this one at 0 and `other` at 1.
    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            face: self.face.lerp_to_gamma(other.face, t),
            hover: self.hover.lerp_to_gamma(other.hover, t),
            side: self.side.lerp_to_gamma(other.side, t),
            text: self.text.lerp_to_gamma(other.text, t),
        }
    }
}

const ORANGE: Paint = Paint {
    face: c::ACCENT,
    hover: c::ACCENT_LIGHT,
    side: c::ACCENT_DEEP,
    text: c::ON_ACCENT,
};
const DARK: Paint = Paint {
    face: c::BUTTON,
    hover: c::BUTTON_LIGHT,
    side: c::BUTTON_SIDE,
    text: c::TEXT,
};
const RED: Paint = Paint {
    face: c::RED_BUTTON,
    hover: c::RED_BUTTON_LIGHT,
    side: c::RED_BUTTON_SIDE,
    text: c::TEXT,
};

/// Pressed right now. egui's own answer ends when a press gets too long for a click; here
/// it lasts until the button is let go or the pointer leaves.
fn held(ui: &Ui, resp: &Response) -> bool {
    let id = resp.id.with("held");
    let before = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default();
    let down = ui.input(|i| i.pointer.primary_down());
    let now = resp.is_pointer_button_down_on() || (before && down);
    if now != before {
        ui.data_mut(|d| d.insert_temp(id, now));
    }
    now && resp.contains_pointer()
}

/// A button with thickness: a face on top of a darker side. The face sinks while it is
/// pressed, and stays low when `down`. `resp` covers both; returns the face to write on.
fn raised(
    ui: &Ui,
    resp: &Response,
    radius: impl Into<CornerRadius>,
    depth: f32,
    paint: Paint,
    down: bool,
) -> Rect {
    let pressed = down || held(ui, resp);
    let sunk = ui.ctx().animate_bool_with_time(resp.id, pressed, 0.06);
    let base = resp.rect;
    let radius = radius.into();
    let top = base.top() + (sunk * (depth - 1.0).max(0.0)).round();
    let face = Rect::from_min_size(
        egui::pos2(base.left(), top),
        vec2(base.width(), base.height() - depth),
    );
    let side = Rect::from_min_max(egui::pos2(base.left(), top), base.max);
    let p = ui.painter();
    p.rect_filled(side, radius, paint.side);
    let hovered = resp.hovered() && !pressed;
    p.rect_filled(face, radius, if hovered { paint.hover } else { paint.face });
    if resp.has_focus() {
        p.rect_stroke(
            face,
            radius,
            Stroke::new(2.0, c::TEXT),
            egui::StrokeKind::Inside,
        );
    }
    face
}

/// How a round button looks.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Only the glyph, a circle on hover.
    Bare,
    /// Flat on a circle that hardly stands out: the header.
    Soft,
    /// The same in red: leaving.
    Leave,
    Plain,
    /// Something is switched off: red and pressed in.
    Off,
    /// The voice is being sent: orange and pressed in.
    Live,
    /// Orange and raised: the thing to press now.
    Main,
}

/// Height of the side of a round button, which adds to its width `d`.
pub fn round_depth(d: f32) -> f32 {
    if d < 32.0 { 3.0 } else { 5.0 }
}

/// `d`: width; all but the bare ones are [`round_depth`] taller.
pub fn round_button(ui: &mut Ui, glyph: &str, d: f32, tone: Tone) -> Response {
    let paint = match tone {
        Tone::Bare | Tone::Soft | Tone::Leave => return bare_button(ui, glyph, d, tone),
        Tone::Plain => DARK,
        Tone::Off => RED,
        Tone::Live | Tone::Main => ORANGE,
    };
    let (_, resp) = ui.allocate_exact_size(vec2(d, d + round_depth(d)), Sense::click());
    let down = matches!(tone, Tone::Off | Tone::Live);
    let face = raised(ui, &resp, d / 2.0, round_depth(d), paint, down);
    ui.painter().text(
        face.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, (d * 0.44).round()),
        paint.text,
    );
    clickable(resp)
}

/// Raised buttons joined in one piece. Returns the number of the clicked one; the one that
/// is `danger` turns red under the pointer.
pub fn button_group(ui: &mut Ui, buttons: &[(&str, &str)], danger: usize) -> Option<usize> {
    let (size, depth, round) = (vec2(30.0, 25.0), 3.0, 9);
    let last = buttons.len().saturating_sub(1);
    let mut clicked = None;
    let all = vec2(size.x * buttons.len() as f32 + last as f32, size.y);
    ui.allocate_ui_with_layout(all, Layout::left_to_right(Align::Center), |ui| {
        // The gap is the line between them.
        ui.spacing_mut().item_spacing.x = 1.0;
        for (i, (glyph, tip)) in buttons.iter().enumerate() {
            let (_, resp) = ui.allocate_exact_size(size, Sense::click());
            let paint = if i == danger && resp.hovered() {
                RED
            } else {
                DARK
            };
            let end = |at: usize| if i == at { round } else { 0 };
            let corners = CornerRadius {
                nw: end(0),
                sw: end(0),
                ne: end(last),
                se: end(last),
            };
            let face = raised(ui, &resp, corners, depth, paint, false);
            ui.painter().text(
                face.center(),
                Align2::CENTER_CENTER,
                glyph,
                icon(glyph, 11.0),
                paint.text,
            );
            if clickable(resp).on_hover_text(*tip).clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

fn bare_button(ui: &mut Ui, glyph: &str, d: f32, tone: Tone) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), Sense::click());
    let still = match tone {
        Tone::Soft => c::SECTION,
        Tone::Leave => c::RED_TINT,
        _ => Color32::TRANSPARENT,
    };
    let (fill, color, zoom) = match (held(ui, &resp), resp.hovered(), tone) {
        (true, _, Tone::Leave) => (c::RED_BUTTON_SIDE, c::TEXT, 0.88),
        (true, _, _) => (c::CONTROL, c::ACCENT, 0.88),
        (_, true, Tone::Leave) => (c::RED_BUTTON, c::TEXT, 1.0),
        (_, true, _) => (c::RAISED, c::TEXT, 1.0),
        (_, _, Tone::Leave) => (still, c::RED, 1.0),
        _ => (still, c::TEXT_SECONDARY, 1.0),
    };
    let p = ui.painter();
    p.circle_filled(rect.center(), d / 2.0 * zoom, fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, (d * 0.5 * zoom).round()),
        color,
    );
    clickable(resp)
}

/// Words to click.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let font = regular(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(0.0, 12.0), Sense::click());
    let color = if held(ui, &resp) {
        c::ACCENT
    } else if resp.hovered() {
        c::TEXT
    } else {
        c::TEXT_SECONDARY
    };
    let at = rect.left_center() - vec2(0.0, galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    clickable(resp)
}

/// How a person's character looks right now.
#[derive(Clone, Copy, Default)]
pub struct Mood {
    /// How loudly they talk: 0 is silence, 1 is the loudest.
    pub voice: f32,
    /// The microphone is off: the eyes are closed.
    pub muted: bool,
    /// The number of the character they have chosen; otherwise it is that of the user.
    pub face: Option<u32>,
}

/// Colour behind a person's character. Made of its number, usually the server's permanent one
/// of the user, so it survives a change of the nickname; the golden ratio puts neighbours far
/// apart.
fn backdrop(user: u32) -> Color32 {
    // Numbers that land on a similar hue still differ in depth.
    let (s, v) = [(0.62, 1.0), (0.78, 0.86), (0.45, 0.96)][user as usize % 3];
    egui::ecolor::HsvaGamma {
        h: hue(user),
        s,
        v,
        a: 1.0,
    }
    .into()
}

const SHAPES: u32 = 20;

/// 7 and the number of shapes have no common divisor: neighbours differ, all are used.
fn shape_of(face: u32) -> u32 {
    face.wrapping_mul(7) % SHAPES
}

/// The shape of the dark middle; it has nothing to do with that of the outline.
fn middle_of(face: u32) -> u32 {
    (face.wrapping_mul(0x9E37_79B1) >> 16) % SHAPES
}

/// The biggest circle in a shape, as a part of its size: how far below the centre it is and its
/// radius.
fn inside(shape: u32) -> (f32, f32) {
    match shape {
        0 | 10 => (0.0, 0.92),
        1 | 3 => (0.0, 0.86),
        2 => (0.0, 0.74),
        4 => (0.12, 0.86),
        5 => (0.2, 0.78),
        6 => (-0.05, 0.8),
        7 => (0.0, 0.7),
        8 => (0.1, 0.86),
        11 => (0.14, 0.68),
        12 => (0.0, 0.76),
        13 => (0.02, 0.68),
        14 => (-0.06, 0.72),
        15 => (0.0, 0.7),
        16 => (-0.06, 0.76),
        17 => (0.22, 0.76),
        18 => (-0.07, 0.7),
        19 => (0.14, 0.68),
        _ => (0.0, 0.82),
    }
}

/// The number of a character of this shape, otherwise as random as `number`.
pub fn face_of_shape(number: u32, shape: i32) -> u32 {
    // Does not wrap around at the end.
    let start = number / SHAPES % (u32::MAX / SHAPES) * SHAPES;
    // 3 undoes the 7 of `shape_of`: 21 is 1 more than all shapes.
    start + shape.rem_euclid(SHAPES as i32) as u32 * 3 % SHAPES
}

fn hue(face: u32) -> f32 {
    (f64::from(face) * 0.618_033_988_749_895).fract() as f32
}

/// A filled shape with a soft edge. Unlike egui's own it may bend inwards, as long as all of its
/// edge is seen from its middle.
fn smooth(points: &[egui::Pos2], color: Color32, pixels_per_point: f32) -> egui::Mesh {
    let n = points.len();
    let sum = points.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex((sum / n as f32).to_pos2(), color);
    for i in 0..n {
        // Clockwise: outwards is to the left of the way.
        let way = (points[(i + 1) % n] - points[(i + n - 1) % n]).normalized();
        let out = vec2(way.y, -way.x) * 0.5 / pixels_per_point;
        mesh.colored_vertex(points[i] - out, color);
        mesh.colored_vertex(points[i] + out, Color32::TRANSPARENT);
        let (a, b) = (1 + 2 * i as u32, 1 + 2 * ((i + 1) % n) as u32);
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b + 1);
        mesh.add_triangle(a, b + 1, b);
    }
    mesh
}

/// Outline of a character within a circle of radius `r`. Made of discs and rounded polygons
/// of one colour, so any of them may overlap.
fn body(p: &egui::Painter, centre: egui::Pos2, r: f32, shape: u32, color: Color32, wave: Wave) {
    let fill = |points: Vec<Vec2>| {
        // Long sides bend as well.
        let next = points.iter().cycle().skip(1);
        let points = points.iter().zip(next).flat_map(|(&a, &b)| {
            let parts = match wave.strength {
                0.0 => 1,
                _ => ((b - a).length() / 0.12).ceil().max(1.0) as u32,
            };
            (0..parts).map(move |i| a + (b - a) * (i as f32 / parts as f32))
        });
        let points: Vec<_> = points.map(|v| centre + wave.moved(v) * r).collect();
        p.add(if wave.strength == 0.0 {
            egui::Shape::convex_polygon(points, color, Stroke::NONE)
        } else {
            smooth(&points, color, p.pixels_per_point()).into()
        });
    };
    let disc = |x: f32, y: f32, radius: f32| {
        if wave.strength == 0.0 {
            p.circle_filled(centre + vec2(x, y) * r, radius * r, color);
            return;
        }
        let around = (0..32).map(|i| i as f32 / 32.0 * std::f32::consts::TAU);
        fill(
            around
                .map(|a| vec2(x, y) + Vec2::angled(a) * radius)
                .collect(),
        );
    };
    let ring = |count: u32, distance: f32, radius: f32| {
        for i in 0..count {
            let a = i as f32 / count as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            disc(a.cos() * distance, a.sin() * distance, radius);
        }
    };
    // A disc drawn out to a round tip, in one smooth line.
    let drop = |(x, y, big): (f32, f32, f32), (tip_x, tip_y, small): (f32, f32, f32)| {
        let (disc, tip) = (vec2(x, y), vec2(tip_x, tip_y));
        let way = tip - disc;
        // The sides touch both circles this far from the direction of the tip.
        let side = ((big - small) / way.length()).acos();
        let arc = |middle: Vec2, radius: f32, from: f32, to: f32| {
            (0..=24).map(move |i| {
                let a = way.angle() + from + (to - from) * i as f32 / 24.0;
                middle + Vec2::angled(a) * radius
            })
        };
        let around = arc(disc, big, side, std::f32::consts::TAU - side);
        fill(arc(tip, small, -side, side).chain(around).collect());
    };
    // Corners clockwise, rounded by `round`.
    let polygon = |corners: &[(f32, f32)], round: f32| {
        let n = corners.len();
        let at = |i: usize| vec2(corners[i % n].0, corners[i % n].1);
        let mut points = Vec::with_capacity(n * 9);
        for i in 0..n {
            // Outward direction of the side between two corners.
            let out = |from: Vec2, to: Vec2| vec2((to - from).y, (from - to).x).angle();
            let from = out(at(i + n - 1), at(i));
            let turn = (out(at(i), at(i + 1)) - from).rem_euclid(std::f32::consts::TAU);
            for k in 0..=8 {
                let a = from + turn * k as f32 / 8.0;
                points.push(at(i) + Vec2::angled(a) * round);
            }
        }
        fill(points);
    };
    match shape {
        // The logo itself.
        0 => {
            let points = (0..48)
                .map(|i| {
                    let a = i as f32 / 48.0 * std::f32::consts::TAU;
                    let edge = 45.0 + 1.5 * (2.0 * a - 0.4).cos() + 2.2 * (3.0 * a - 1.2).cos();
                    Vec2::angled(a) * edge / 47.0
                })
                .collect();
            fill(points);
        }
        // Square.
        1 => polygon(
            &[(-0.52, -0.52), (0.52, -0.52), (0.52, 0.52), (-0.52, 0.52)],
            0.34,
        ),
        // Flower.
        2 => {
            disc(0.0, 0.0, 0.7);
            ring(6, 0.6, 0.38);
        }
        // Hexagon.
        3 => polygon(
            &[
                (-0.4, -0.7),
                (0.4, -0.7),
                (0.8, 0.0),
                (0.4, 0.7),
                (-0.4, 0.7),
                (-0.8, 0.0),
            ],
            0.18,
        ),
        // Cat.
        4 => {
            disc(0.0, 0.12, 0.86);
            polygon(&[(-0.68, -0.8), (-0.12, -0.5), (-0.66, 0.0)], 0.12);
            polygon(&[(0.68, -0.8), (0.66, 0.0), (0.12, -0.5)], 0.12);
        }
        // Drop.
        5 => drop((0.0, 0.2, 0.78), (0.0, -0.82, 0.16)),
        // Ghost.
        6 => {
            disc(0.0, -0.14, 0.82);
            polygon(
                &[(-0.7, -0.14), (0.7, -0.14), (0.7, 0.6), (-0.7, 0.6)],
                0.12,
            );
            for x in [-0.55, 0.0, 0.55] {
                disc(x, 0.68, 0.27);
            }
        }
        // Clover.
        7 => {
            for (x, y) in [(-0.42, -0.42), (0.42, -0.42), (0.42, 0.42), (-0.42, 0.42)] {
                disc(x, y, 0.5);
            }
            // The four do not meet in the middle.
            disc(0.0, 0.0, 0.3);
        }
        // Bear.
        8 => {
            disc(0.0, 0.1, 0.86);
            disc(-0.62, -0.6, 0.32);
            disc(0.62, -0.6, 0.32);
        }
        // Circle.
        10 => disc(0.0, 0.0, 0.92),
        // Triangle.
        11 => polygon(&[(0.0, -0.56), (0.56, 0.42), (-0.56, 0.42)], 0.34),
        // Rhombus.
        12 => polygon(&[(0.0, -0.66), (0.66, 0.0), (0.0, 0.66), (-0.66, 0.0)], 0.3),
        // Star.
        13 => {
            disc(0.0, 0.0, 0.62);
            for i in 0..5 {
                let up = i as f32 / 5.0 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let at = |a: f32, r: f32| ((up + a).cos() * r, (up + a).sin() * r);
                polygon(&[at(0.0, 0.84), at(0.75, 0.52), at(-0.75, 0.52)], 0.14);
            }
        }
        // Heart.
        14 => {
            drop((-0.42, -0.3, 0.52), (0.0, 0.72, 0.2));
            drop((0.42, -0.3, 0.52), (0.0, 0.72, 0.2));
        }
        // Plus.
        15 => {
            polygon(
                &[(-0.28, -0.72), (0.28, -0.72), (0.28, 0.72), (-0.28, 0.72)],
                0.22,
            );
            polygon(
                &[(-0.72, -0.28), (0.72, -0.28), (0.72, 0.28), (-0.72, 0.28)],
                0.22,
            );
            disc(0.0, 0.0, 0.72);
        }
        // Shield.
        16 => polygon(
            &[
                (-0.6, -0.6),
                (0.6, -0.6),
                (0.6, 0.16),
                (0.0, 0.7),
                (-0.6, 0.16),
            ],
            0.22,
        ),
        // Rabbit.
        17 => {
            disc(0.0, 0.22, 0.76);
            polygon(&[(-0.4, -0.74), (-0.34, 0.0)], 0.22);
            polygon(&[(0.4, -0.74), (0.34, 0.0)], 0.22);
        }
        // Cloud.
        18 => {
            disc(0.0, -0.12, 0.66);
            disc(-0.52, 0.2, 0.44);
            disc(0.52, 0.2, 0.44);
            polygon(
                &[(-0.52, 0.2), (0.52, 0.2), (0.52, 0.42), (-0.52, 0.42)],
                0.22,
            );
        }
        // Crown.
        19 => {
            polygon(
                &[(-0.58, -0.1), (0.58, -0.1), (0.58, 0.62), (-0.58, 0.62)],
                0.2,
            );
            for x in [-0.64, 0.0, 0.64] {
                let base = x * 0.6;
                polygon(&[(x, -0.7), (base + 0.25, 0.2), (base - 0.25, 0.2)], 0.14);
            }
        }
        // Sun.
        _ => {
            disc(0.0, 0.0, 0.8);
            ring(11, 0.78, 0.2);
        }
    }
}

/// How the outline of somebody who talks flows: never twice the same.
#[derive(Clone, Copy, Default)]
struct Wave {
    time: f32,
    /// 0: the outline stands still.
    strength: f32,
}

impl Wave {
    /// Where a point of the still outline is now; both are seen from the centre.
    fn moved(self, at: Vec2) -> Vec2 {
        if self.strength == 0.0 {
            return at;
        }
        let (a, t) = (at.angle(), self.time);
        let edge = 0.050 * (2.0 * a + 2.3 * t).sin()
            + 0.045 * (3.0 * a - 3.1 * t).sin()
            + 0.012 * (5.0 * a + 4.3 * t).sin();
        at * (1.0 + self.strength * edge)
    }
}

const EYES: u32 = 8;

/// The kind of eyes; it has nothing to do with the shapes.
fn eyes_of(face: u32) -> u32 {
    (face.wrapping_mul(0x85EB_CA6B) >> 15) % EYES
}

/// Two eyes around `at` for a character of size `d`; `None`: closed.
fn eyes(p: &egui::Painter, at: egui::Pos2, d: f32, look: Option<u32>) {
    let white = |x: f32, y: f32, r: f32| {
        p.circle_filled(at + vec2(x, y) * d, r * d, c::TEXT);
    };
    let pupil = |x: f32, y: f32, r: f32| {
        p.circle_filled(at + vec2(x, y) * d, r * d, c::BG);
    };
    // A thick line with round ends.
    let line = |points: &[Vec2], width: f32| {
        let points: Vec<_> = points.iter().map(|v| at + *v * d).collect();
        for end in [points[0], points[points.len() - 1]] {
            p.circle_filled(end, width * d / 2.0, c::TEXT);
        }
        p.add(egui::Shape::line(points, Stroke::new(width * d, c::TEXT)));
    };
    for side in [-1.0f32, 1.0] {
        let x = side * 0.09;
        match look {
            None => line(&[vec2(x - 0.055, 0.0), vec2(x + 0.055, 0.0)], 0.05),
            // The logo's, tilted by 6°.
            Some(0) => {
                let y = side * 0.009;
                line(
                    &[vec2(x + 0.009, y - 0.075), vec2(x - 0.009, y + 0.075)],
                    0.085,
                );
            }
            // Round.
            Some(1) => white(x, 0.0, 0.065),
            // Looking aside.
            Some(2) => {
                white(x * 1.05, 0.0, 0.085);
                pupil(x * 1.05 + 0.028, 0.01, 0.042);
            }
            // Laughing.
            Some(3) => {
                let arc: Vec<_> = (0..=10)
                    .map(|i| {
                        let a = std::f32::consts::PI * (1.0 + i as f32 / 10.0);
                        vec2(x * 1.05, 0.03) + Vec2::angled(a) * vec2(0.062, 0.075)
                    })
                    .collect();
                line(&arc, 0.042);
            }
            // One big and one small.
            Some(4) => {
                let r = if side < 0.0 { 0.09 } else { 0.055 };
                white(x * 1.05, 0.0, r);
                pupil(x * 1.05, 0.0, r * 0.45);
            }
            // Sparks.
            Some(5) => {
                line(&[vec2(x, -0.065), vec2(x, 0.065)], 0.045);
                line(&[vec2(x - 0.05, 0.0), vec2(x + 0.05, 0.0)], 0.045);
            }
            // Brave: leaning towards each other.
            Some(6) => line(&[vec2(x * 1.35, -0.045), vec2(x * 0.75, 0.035)], 0.07),
            // Wide awake: tall, with a spark.
            _ => {
                line(&[vec2(x, -0.045), vec2(x, 0.045)], 0.115);
                pupil(x, 0.025, 0.04);
            }
        }
    }
}

/// A person as the logo's character: outline and colour are of their own.
pub fn face(p: &egui::Painter, centre: egui::Pos2, d: f32, user: u32, mood: Mood) {
    let loud = mood.voice;
    let own = mood.face.unwrap_or(user);
    let shape = shape_of(own);
    // The outline of somebody who talks is orange, flows and grows with the voice.
    let talks = (loud / 0.15).min(1.0);
    let wave = Wave {
        // Everybody's flows in its own way.
        time: crate::motion::flow(p.ctx()) + (user % 97) as f32,
        strength: talks * (0.6 + 0.4 * loud),
    };
    let color = backdrop(own).lerp_to_gamma(c::ACCENT, talks);
    body(p, centre, d * (0.5 + 0.17 * loud), shape, color, wave);
    // The rest swells only a little.
    let d = d * (1.0 + 0.05 * loud);
    let front = centre + vec2(-d * 0.01, d * 0.01);
    let middle = middle_of(own);
    let (front, r) = if middle == shape {
        (front, d * 0.34)
    } else {
        // With an edge of the outline around it everywhere.
        let (down, free) = inside(shape);
        // Ears and corners reach further than the rest.
        let reach = match middle {
            4 | 6 | 8 => 0.88,
            1 | 19 => 0.94,
            _ => 1.0,
        };
        (
            front + vec2(0.0, down * d * 0.5),
            d * 0.5 * (free - 0.1).min(0.68) * reach,
        )
    };
    body(p, front, r, middle, c::BG, Wave::default());
    let front = front + vec2(0.0, inside(middle).0 * r);
    let look = if mood.muted { None } else { Some(eyes_of(own)) };
    eyes(p, front, d, look);
}

/// [`face`] as a part of a line. Another one of the same user takes its place smoothly.
pub fn avatar(ui: &mut Ui, user: u32, d: f32, mood: Mood) {
    // With room for the outline of someone who talks.
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d + 12.0), Sense::hover());
    let id = Id::unique(("avatar", user, d as u32));
    let (now, size) = changing(ui.ctx(), id, mood.face.unwrap_or(user));
    let loud = voice(ui.ctx(), id.with("voice"), mood.voice);
    let mood = Mood {
        face: Some(now),
        voice: loud,
        ..mood
    };
    face(ui.painter(), rect.center(), d * size, user, mood);
}

/// Height of a [`person`].
const PERSON_HEIGHT: f32 = 80.0;

/// A person in the room: the character, the name below and signs on the corners (below: the
/// sound, above: the role).
pub fn person(
    ui: &mut Ui,
    faces: Option<&mut Faces>,
    user: u32,
    name: &str,
    me: bool,
    mood: Mood,
    [corner, rank]: [Option<(&'static str, Color32)>; 2],
) -> Response {
    const D: f32 = 42.0;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), PERSON_HEIGHT), Sense::click());
    let held = held(ui, &resp);
    if held || resp.hovered() || resp.has_focus() {
        let fill = if held { c::CONTROL } else { c::RAISED };
        ui.painter().rect_filled(rect, size::ROW_RADIUS, fill);
    }
    let centre = egui::pos2(rect.center().x, rect.top() + 32.0);
    let p = ui.painter();
    if let Some(faces) = faces {
        faces.put(user, mood, centre, if held { D * 0.9 } else { D }, false);
        if let Some((glyph, color)) = corner {
            faces.sign(vec2(16.0, 15.0), glyph, color);
        }
        if let Some((glyph, color)) = rank {
            faces.sign(vec2(16.0, -15.0), glyph, color);
        }
    }
    let (font, color) = match (me, mood.muted) {
        (true, _) => (semibold(13.0), c::ACCENT),
        (false, true) => (regular(13.0), c::TEXT_SECONDARY),
        (false, false) => (regular(13.0), c::TEXT),
    };
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 4.0);
    let galley = p.layout_job(job);
    let at = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 60.0);
    p.galley(at, galley, color);
    clickable(resp)
}

const PLATE: Paint = Paint {
    face: c::SECTION,
    hover: c::NAV,
    side: c::BLACK,
    text: c::TEXT,
};
const PLATE_HEIGHT: f32 = 62.0;
const PLATE_DEPTH: f32 = 5.0;

/// A raised card to press; `add` draws on its face.
pub fn plate(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
    let (_, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), PLATE_HEIGHT), Sense::click());
    let radius = f32::from(size::CARD_RADIUS);
    let face = raised(ui, &resp, radius, PLATE_DEPTH, PLATE, false);
    add(&mut on_plate(ui, face, 1.0));
    clickable(resp)
}

/// The space on the face of a [`plate`].
fn on_plate(ui: &mut Ui, face: Rect, opacity: f32) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("plate")
            .max_rect(face.shrink2(vec2(12.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 10.0;
    child.style_mut().interaction.selectable_labels = false;
    child.multiply_opacity(opacity);
    child
}

/// How many people stand side by side in a room as wide as `ui`.
pub fn columns(ui: &Ui) -> usize {
    (((ui.available_width() - 8.0) / 80.0) as usize).max(3)
}

/// A room of the list. Closed it is a [`plate`] to press, open a flat card with its people;
/// in between it grows and one content fades into the other. `lines`: of people, when open.
/// `add` draws the closed look (false) or the open one (true).
pub fn room(ui: &mut Ui, open: bool, lines: usize, mut add: impl FnMut(&mut Ui, bool)) -> Response {
    let (ctx, id) = (ui.ctx().clone(), ui.scope_id());
    let full = 10.0 + size::ROW_HEIGHT + PERSON_HEIGHT * lines as f32;
    let (part, height) = if open {
        (1.0, full)
    } else {
        (0.0, PLATE_HEIGHT)
    };
    let part = glide(&ctx, id.with("open"), part, 0.02);
    let height = glide(&ctx, id.with("height"), height, 0.3).round();

    let sense = if open { Sense::hover() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let paint = Paint {
        hover: if open { PLATE.face } else { PLATE.hover },
        ..PLATE
    };
    let depth = (PLATE_DEPTH * (1.0 - part)).round();
    let radius = f32::from(size::CARD_RADIUS);
    let face = raised(ui, &resp, radius, depth, paint, false);
    // On the way both names are at the same place.
    let apart = vec2(-6.0, 4.0);
    if part < 1.0 {
        let head = Rect::from_min_size(
            face.min + apart * part,
            vec2(face.width(), PLATE_HEIGHT - PLATE_DEPTH),
        );
        let mut child = on_plate(ui, head, 1.0 - part);
        child.shrink_clip_rect(face);
        add(&mut child, false);
    }
    if part > 0.0 {
        let whole = Rect::from_min_size(rect.min, vec2(rect.width(), full)).shrink(4.0);
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt("room")
                .max_rect(whole.translate(-apart * (1.0 - part)))
                .layout(Layout::top_down(Align::Min)),
        );
        child.spacing_mut().item_spacing.y = 0.0;
        child.multiply_opacity(part);
        child.shrink_clip_rect(face);
        add(&mut child, true);
    }
    if open { resp } else { clickable(resp) }
}

/// The look of a closed [`room`]: `add` gets the space left of the `people`, who are put
/// into `faces`.
pub fn door(
    ui: &mut Ui,
    people: &[(u32, Mood)],
    faces: Option<&mut Faces>,
    add: impl FnOnce(&mut Ui),
) {
    const D: f32 = 28.0;
    const STEP: f32 = 19.0;
    const MOST: usize = 4;
    let mut inner = ui.max_rect();
    let extra = people.len().saturating_sub(MOST);
    if extra > 0 {
        let at = inner.right_center();
        let r = ui.painter().text(
            at,
            Align2::RIGHT_CENTER,
            format!("+{extra}"),
            semibold(12.0),
            c::TEXT_SECONDARY,
        );
        inner.max.x = r.left() - 4.0;
    }
    let shown = people.len().min(MOST);
    if shown > 0 {
        let width = D + STEP * (shown - 1) as f32;
        let left = inner.right() - width + D / 2.0;
        if let Some(faces) = faces {
            for (i, (user, mood)) in people.iter().enumerate() {
                // The rest are behind the last one, too small to see.
                let x = left + STEP * i.min(MOST - 1) as f32;
                let d = if i < MOST { D } else { 0.0 };
                faces.put(*user, *mood, egui::pos2(x, inner.center().y), d, true);
            }
        }
        inner.max.x -= width + 8.0;
    }
    ui.set_max_width(inner.width());
    add(ui);
}

/// Glyph in a rounded square: servers and channels.
pub fn tile(ui: &mut Ui, glyph: &str, d: f32, active: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), Sense::hover());
    let (fill, color) = if active {
        (c::ACCENT_CIRCLE, c::ACCENT)
    } else {
        (c::RAISED, c::TEXT_SECONDARY)
    };
    ui.painter().rect_filled(rect, d * 0.3, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, (d * 0.5).round()),
        color,
    );
}

/// A full-width line that can be clicked; lighter under the pointer.
pub fn row(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let held = held(ui, &resp);
    let sunk = if held { 2.0 } else { 0.0 };
    if held || resp.hovered() || resp.has_focus() {
        let fill = if held { c::CONTROL } else { c::RAISED };
        ui.painter()
            .rect_filled(rect.shrink(sunk), size::ROW_RADIUS, fill);
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(8.0 + sunk, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    // Selectable text would take the clicks meant for the row.
    child.style_mut().interaction.selectable_labels = false;
    add(&mut child);
    clickable(resp)
}

/// Lines that belong together, on a raised card. Nothing is drawn if `add` adds nothing.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    const DEPTH: f32 = 4.0;
    let below = [(); 2].map(|()| ui.painter().add(egui::Shape::Noop));
    let tag = egui::UiStackInfo::default().with_tag(GROUP);
    let r = ui.scope_builder(UiBuilder::new().ui_stack_info(tag), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(ui.available_width());
        add(ui)
    });
    let card = r.response.rect;
    if card.height() > 1.0 {
        let shape = |rect, fill| egui::epaint::RectShape::filled(rect, size::CARD_RADIUS, fill);
        let side = card.with_max_y(card.bottom() + DEPTH);
        ui.painter().set(below[0], shape(side, c::GROUP_SIDE));
        ui.painter().set(below[1], shape(card, c::ROW));
        ui.add_space(DEPTH + 10.0);
    }
    r.inner
}

const GROUP: &str = "group";

/// What is not a line of a [`group`] keeps away from its edges.
pub fn inset<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    divide(ui);
    Frame::new()
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui)
        })
        .inner
}

/// A thin line between this and what is above it in the [`group`].
pub fn divide(ui: &Ui) {
    let above = ui.min_rect();
    if ui.stack().info.tags.contains(GROUP) && above.height() > 1.0 {
        let x = above.x_range().shrink(14.0);
        let y = ui.cursor().top();
        ui.painter().hline(x, y, Stroke::new(1.0, c::LINE));
    }
}

/// The heading of a [`group`].
pub fn caption(ui: &mut Ui, text: &str) {
    let text = RichText::new(text)
        .font(semibold(12.0))
        .color(c::TEXT_SECTION);
    let around = Margin {
        left: 6,
        right: 6,
        top: 2,
        bottom: 4,
    };
    Frame::new()
        .inner_margin(around)
        .show(ui, |ui| ui.label(text));
}

/// A few words about the [`group`] above.
pub fn hint(ui: &mut Ui, text: &str) {
    Frame::new()
        .inner_margin(Margin {
            left: 6,
            right: 6,
            top: 0,
            bottom: 10,
        })
        .show(ui, |ui| ui.label(secondary(text)));
}

/// The colour of the sign before a line.
fn tint(glyph: &str) -> Color32 {
    use crate::icon as i;
    match glyph {
        i::CROWN_SIMPLE | i::KEY | i::MOON => c::YELLOW,
        i::LOCK_SIMPLE | i::SHIELD | i::SHIELD_STAR | i::HARD_DRIVES | i::GLOBE_HEMISPHERE_WEST => {
            c::BLUE
        }
        i::SIGN_IN | i::HEADPHONES | i::SPEAKER_HIGH | i::CHECK_CIRCLE => c::GREEN,
        i::USER | i::USERS_THREE | i::GAME_CONTROLLER => c::VIOLET,
        i::CLIPBOARD_TEXT | i::WRENCH | i::ARROW_UP | i::ARROW_DOWN | i::POWER => c::GREY,
        i::TRASH | i::PROHIBIT | i::USER_MINUS | i::SIGN_OUT => c::RED,
        _ => c::ACCENT,
    }
}

/// A sign on a rounded square of its colour, with the thickness of a button.
fn sign(p: &egui::Painter, centre: egui::Pos2, d: f32, glyph: &str, color: Color32) {
    let rect = Rect::from_center_size(centre, Vec2::splat(d));
    let radius = d * 0.3;
    let depth = (d * 0.07).round().max(2.0);
    let on = |t: f32| c::SECTION.lerp_to_gamma(color, t);
    p.rect_filled(rect, radius, on(0.12));
    let face = rect.with_max_y(rect.bottom() - depth);
    p.rect_filled(face, radius, on(0.27));
    p.text(
        face.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, (d * 0.54).round()),
        color,
    );
}

/// The sign of a whole sheet: raised, in its full colour.
fn emblem(p: &egui::Painter, rect: Rect, glyph: &str, color: Color32) {
    let radius = rect.width() * 0.3;
    p.rect_filled(rect, radius, color.lerp_to_gamma(c::BLACK, 0.4));
    let face = rect.with_max_y(rect.bottom() - 4.0);
    p.rect_filled(face, radius, color);
    // Yellow is too light for white.
    let on = if color.intensity() > 0.7 {
        c::BG
    } else {
        c::TEXT
    };
    p.text(
        face.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, (rect.width() * 0.52).round()),
        on,
    );
}

/// What stands in a line of a [`group`].
pub struct Line<'a> {
    pub glyph: &'a str,
    pub color: Color32,
    pub text: &'a str,
    /// On the right: how it is now.
    pub value: &'a str,
    /// Opens something else.
    pub leads: bool,
    pub danger: bool,
}

/// A line of a [`group`] that can be clicked. A long text takes several lines.
pub fn line(ui: &mut Ui, l: &Line<'_>) -> Response {
    const TILE: f32 = 32.0;
    let width = ui.available_width();
    let arrow = if l.leads { 18.0 } else { 0.0 };
    let color = if l.danger { c::RED } else { c::TEXT };
    let all = width - 12.0 - TILE - 12.0 - arrow - 14.0;
    let p = ui.painter();
    let whole = p.layout_no_wrap(l.text.into(), regular(15.0), color);
    // The text comes first; a value that would hardly be seen is left out.
    let left = (all - whole.size().x - 10.0).min(width * 0.36);
    let value = if left < 40.0 { "" } else { l.value };
    let mut job =
        egui::text::LayoutJob::simple_singleline(value.into(), regular(13.0), c::TEXT_SECONDARY);
    job.wrap = egui::text::TextWrapping::truncate_at_width(left.max(0.0));
    let value = p.layout_job(job);
    let text = p.layout(l.text.into(), regular(15.0), color, all);
    divide(ui);
    let height = (text.size().y + 20.0).max(50.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let sunk = lit(ui, rect, &resp);
    let p = ui.painter();
    let (left, middle) = (rect.left() + 12.0 + sunk, rect.center().y);
    sign(
        p,
        egui::pos2(left + TILE / 2.0, middle),
        TILE,
        l.glyph,
        l.color,
    );
    let at = egui::pos2(left + TILE + 12.0, middle - text.size().y / 2.0);
    p.galley(at, text, color);
    let right = rect.right() - 14.0 - sunk;
    if l.leads {
        caret(p, egui::pos2(right - 4.0, middle));
    }
    let at = egui::pos2(
        right - arrow - value.size().x,
        middle - value.size().y / 2.0,
    );
    p.galley(at, value, c::TEXT_SECONDARY);
    clickable(resp)
}

/// Lights a line under the pointer; returns by how much it is pressed in.
fn lit(ui: &Ui, rect: Rect, resp: &Response) -> f32 {
    let held = held(ui, resp);
    let sunk = if held { 2.0 } else { 0.0 };
    if held || resp.hovered() || resp.has_focus() {
        let fill = if held { c::CONTROL } else { c::RAISED };
        ui.painter()
            .rect_filled(rect.shrink(4.0 + sunk / 2.0), size::ROW_RADIUS, fill);
    }
    sunk
}

/// Points to the right.
fn caret(p: &egui::Painter, at: egui::Pos2) {
    let stroke = Stroke::new(2.0, c::GREY);
    let points = [(-2.5, -5.0), (2.5, 0.0), (-2.5, 5.0)];
    let points = points.map(|(x, y)| at + vec2(x, y));
    p.add(egui::Shape::line(points.to_vec(), stroke));
}

/// A line of a menu. One that ends with "…" leads to something else and shows it with an
/// arrow instead.
pub fn menu_row(ui: &mut Ui, glyph: &str, text: &str, danger: bool) -> Response {
    value_row(ui, glyph, text, "", danger)
}

/// A [`menu_row`] that says how it is now.
pub fn value_row(ui: &mut Ui, glyph: &str, text: &str, value: &str, danger: bool) -> Response {
    let short = text.strip_suffix('…');
    let l = Line {
        glyph,
        color: if danger { c::RED } else { tint(glyph) },
        text: short.unwrap_or(text),
        value,
        leads: short.is_some(),
        danger,
    };
    line(ui, &l)
}

/// Tells what is going on; there is nothing to click.
pub fn busy_row(ui: &mut Ui, glyph: &str, text: &str) {
    let l = Line {
        glyph,
        color: tint(glyph),
        text,
        value: "",
        leads: false,
        danger: false,
    };
    line(ui, &l);
}

/// A [`value_row`] that leads to a page.
pub fn page_row(ui: &mut Ui, glyph: &str, text: &str, value: &str) -> Response {
    let l = Line {
        glyph,
        color: tint(glyph),
        text,
        value,
        leads: true,
        danger: false,
    };
    line(ui, &l)
}

/// Numbers side by side, each above what it is.
pub fn numbers(ui: &mut Ui, all: &[(String, &str, Color32)]) {
    group(ui, |ui| {
        let size = vec2(ui.available_width(), 58.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let width = rect.width() / all.len() as f32;
        let p = ui.painter();
        for (i, (number, name, color)) in all.iter().enumerate() {
            let x = rect.left() + width * (i as f32 + 0.5);
            let text = |y, text: &str, font, color| {
                let at = egui::pos2(x, rect.top() + y);
                p.text(at, Align2::CENTER_CENTER, text, font, color);
            };
            text(22.0, number, semibold(18.0), *color);
            text(42.0, name, regular(12.0), c::TEXT_SECTION);
            if i > 0 {
                let x = rect.left() + width * i as f32;
                p.vline(x, rect.y_range().shrink(14.0), Stroke::new(1.0, c::LINE));
            }
        }
    });
}

/// Short facts in the middle: sign, text and colour of each.
pub fn chips(ui: &mut Ui, all: &[(&str, &str, Color32)]) {
    const GAP: f32 = 6.0;
    let room = ui.available_width();
    let p = ui.painter().clone();
    let made = all.iter().map(|(glyph, text, color)| {
        let mut job =
            egui::text::LayoutJob::simple_singleline((*text).into(), semibold(12.0), c::TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room - 50.0);
        let text = p.layout_job(job);
        (*glyph, text.size().x + 38.0, text, *color)
    });
    let mut lines: Vec<(f32, Vec<_>)> = Vec::new();
    for chip in made {
        match lines.last_mut() {
            Some((width, line)) if *width + GAP + chip.1 <= room => {
                *width += GAP + chip.1;
                line.push(chip);
            }
            _ => lines.push((chip.1, vec![chip])),
        }
    }
    for (width, line) in lines {
        let (rect, _) = ui.allocate_exact_size(vec2(room, 26.0), Sense::hover());
        let mut x = rect.center().x - width / 2.0;
        for (glyph, width, text, color) in line {
            let chip = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(width, 26.0));
            p.rect_filled(chip, 13.0, c::SECTION.lerp_to_gamma(color, 0.2));
            let at = chip.left_center() + vec2(16.0, 0.0);
            p.text(at, Align2::CENTER_CENTER, glyph, icon(glyph, 14.0), color);
            let at = chip.left_center() + vec2(27.0, -text.size().y / 2.0);
            p.galley(at, text, c::TEXT);
            x += width + GAP;
        }
        ui.add_space(GAP);
    }
}

/// Tab, pressed in when selected, with a dot when there is something new behind it.
pub fn tab(ui: &mut Ui, text: &str, selected: bool, news: bool) -> Response {
    let color = if selected { c::ON_ACCENT } else { c::TEXT };
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), semibold(13.0), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(110.0);
    let galley = ui.painter().layout_job(job);
    let depth = 3.0;
    let size = galley.size() + vec2(26.0, 13.0 + depth);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let paint = if selected { ORANGE } else { DARK };
    let face = raised(ui, &resp, 12.0, depth, paint, false);
    ui.painter()
        .galley(face.center() - galley.size() / 2.0, galley, color);
    if news {
        news_dot(ui, rect.right_top() + vec2(-5.0, 5.0));
    }
    clickable(resp)
}

/// Joined buttons of equal width, one of them chosen: name and whether it has news.
/// Returns the number of the clicked one.
pub fn segments(ui: &mut Ui, names: &[(&str, bool)], chosen: usize) -> Option<usize> {
    const DEPTH: f32 = 4.0;
    let last = names.len().saturating_sub(1);
    let width = (ui.available_width() - last as f32) / names.len() as f32;
    let mut clicked = None;
    let all = vec2(ui.available_width(), 34.0 + DEPTH);
    ui.allocate_ui_with_layout(all, Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for (i, (name, news)) in names.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(vec2(width, all.y), Sense::click());
            let on = if i == chosen { 1.0 } else { 0.0 };
            let on = glide(ui.ctx(), resp.id.with("chosen"), on, 0.02);
            let paint = DARK.mix(ORANGE, on);
            let end = |at: usize| if i == at { size::FIELD_RADIUS } else { 0 };
            let corners = CornerRadius {
                nw: end(0),
                sw: end(0),
                ne: end(last),
                se: end(last),
            };
            let face = raised(ui, &resp, corners, DEPTH, paint, false);
            let mut job = egui::text::LayoutJob::simple_singleline(
                (*name).to_owned(),
                semibold(13.0),
                paint.text,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(width - 28.0);
            let galley = ui.painter().layout_job(job);
            ui.painter()
                .galley(face.center() - galley.size() / 2.0, galley, paint.text);
            if *news {
                news_dot(ui, rect.right_top() + vec2(-10.0, 10.0));
            }
            if clickable(resp).clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

/// A message to draw with [`bubble`].
pub struct Bubble<'a> {
    /// See [`face`].
    pub face: u32,
    pub name: &'a str,
    pub text: &'a str,
    pub time: &'a str,
    /// Ours are orange and on the right.
    pub me: bool,
    /// The first and the last of several messages in a row from one person.
    pub first: bool,
    pub last: bool,
}

pub fn bubble(ui: &mut Ui, b: &Bubble<'_>) {
    const FACE: f32 = 30.0;
    const PAD: Vec2 = vec2(12.0, 7.0);
    const DEPTH: f32 = 2.0;
    let (fill, side, color, faint) = if b.me {
        (c::ACCENT, c::ACCENT_DEEP, c::ON_ACCENT, c::ACCENT_FAINT)
    } else {
        (c::PILL, c::SECTION, c::TEXT, c::GREY)
    };
    let beside = if b.me { 0.0 } else { FACE + 8.0 };
    let widest = (ui.available_width() * 0.84 - beside - 2.0 * PAD.x).max(80.0);
    let p = ui.painter();
    let text = p.layout(b.text.to_owned(), regular(14.0), color, widest);
    let time = p.layout_no_wrap(b.time.to_owned(), regular(10.0), faint);
    let name = (b.first && !b.me).then(|| {
        let color = backdrop(b.face).lerp_to_gamma(Color32::WHITE, 0.3);
        let mut job =
            egui::text::LayoutJob::simple_singleline(b.name.to_owned(), semibold(12.0), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(widest);
        p.layout_job(job)
    });

    // The time goes into the last line of the text if there is room.
    let end = text.rows.last().map_or(0.0, |r| r.rect().right()) + 8.0 + time.size().x;
    let below = if end > widest { 12.0 } else { 0.0 };
    let above = name.as_ref().map_or(0.0, |n| n.size().y + 2.0);
    let mut width = text.size().x.max(name.as_ref().map_or(0.0, |n| n.size().x));
    width = width.max(if below > 0.0 { time.size().x } else { end });
    let inside = vec2(width, above + text.size().y + below);

    let size = inside + 2.0 * PAD + vec2(0.0, DEPTH);
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    if !ui.is_rect_visible(line) {
        return;
    }
    let left = if b.me {
        line.right() - size.x
    } else {
        line.left() + beside
    };
    let rect = Rect::from_min_size(egui::pos2(left, line.top()), size);
    // Corners towards the speaker are tight where messages follow each other.
    let (round, tight) = (16, 5);
    let near_top = if b.first { round } else { tight };
    let corners = if b.me {
        CornerRadius {
            nw: round,
            sw: round,
            ne: near_top,
            se: tight,
        }
    } else {
        CornerRadius {
            nw: near_top,
            sw: tight,
            ne: round,
            se: round,
        }
    };
    let p = ui.painter();
    let front = rect.with_max_y(rect.bottom() - DEPTH);
    p.rect_filled(front.translate(vec2(0.0, DEPTH)), corners, side);
    p.rect_filled(front, corners, fill);
    if b.last && !b.me {
        let centre = egui::pos2(line.left() + FACE / 2.0, rect.bottom() - FACE / 2.0);
        face(p, centre, FACE, b.face, Mood::default());
    }
    let at = front.min + PAD;
    if let Some(name) = name {
        p.galley(at, name, c::TEXT);
    }
    let corner = front.max - vec2(PAD.x, PAD.y - 1.0) - time.size();
    p.galley(corner, time, faint);
    // A label, so that the text can be selected and copied.
    let place = Rect::from_min_size(at + vec2(0.0, above), text.size());
    // In a place of its own: it must not move the end of the bubble.
    ui.new_child(UiBuilder::new().max_rect(place))
        .add(egui::Label::new(text).selectable(true));
}

/// Something that happened, between the messages.
pub fn event(ui: &mut Ui, text: &str, error: bool) {
    let (fill, color) = if error {
        (c::RED_CIRCLE, c::RED)
    } else {
        (c::SECTION, c::GREY)
    };
    let widest = ui.available_width() - 40.0;
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), regular(12.0), color, widest);
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    let size = galley.size() + vec2(20.0, 8.0);
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    let rect = Rect::from_center_size(line.center(), size);
    ui.painter().rect_filled(rect, 12.0, fill);
    let top = egui::pos2(rect.center().x, rect.top() + 4.0);
    ui.painter().galley(top, galley, color);
}

pub fn news_dot(ui: &Ui, at: egui::Pos2) {
    ui.painter().circle_filled(at, 5.0, c::ACCENT);
}

/// The main action of a screen.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    wide_button(ui, text, ORANGE)
}

pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    wide_button(ui, text, DARK)
}

/// A [`secondary_button`] with a sign before the text.
pub fn sign_button(ui: &mut Ui, glyph: &'static str, text: &str) -> Response {
    signed_button(ui, glyph, text, DARK)
}

/// A [`primary_button`] with a sign before the text.
pub fn main_button(ui: &mut Ui, glyph: &'static str, text: &str) -> Response {
    signed_button(ui, glyph, text, ORANGE)
}

fn signed_button(ui: &mut Ui, glyph: &'static str, text: &str, paint: Paint) -> Response {
    let resp = wide_button(ui, "", paint);
    let p = ui.painter();
    let sign = p.layout_no_wrap(glyph.to_owned(), icon(glyph, 20.0), paint.text);
    let text = p.layout_no_wrap(text.to_owned(), semibold(15.0), paint.text);
    let width = sign.size().x + 8.0 + text.size().x;
    let sunk = if held(ui, &resp) { 5.0 } else { 0.0 };
    let face = resp.rect.with_max_y(resp.rect.bottom() - 5.0);
    let mut at = face.center() + vec2(-width / 2.0, sunk);
    for part in [sign, text] {
        let size = part.size();
        p.galley(at - vec2(0.0, size.y / 2.0), part, paint.text);
        at.x += size.x + 8.0;
    }
    resp
}

fn wide_button(ui: &mut Ui, text: &str, paint: Paint) -> Response {
    let size = vec2(ui.available_width(), size::BUTTON_HEIGHT);
    let (_, resp) = ui.allocate_exact_size(size, Sense::click());
    let face = raised(ui, &resp, f32::from(size::ROW_RADIUS), 5.0, paint, false);
    ui.painter().text(
        face.center(),
        Align2::CENTER_CENTER,
        text,
        semibold(15.0),
        paint.text,
    );
    clickable(resp)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Yes,
    No,
}

/// "Cancel" and the action of a sheet, side by side.
fn answer(ui: &mut Ui, yes: &str, danger: bool) -> Option<Answer> {
    ui.add_space(12.0);
    ui.columns(2, |ui| {
        let no = secondary_button(&mut ui[0], tr("Cancel", "Отмена")).clicked();
        let yes = if danger {
            wide_button(&mut ui[1], yes, RED)
        } else {
            primary_button(&mut ui[1], yes)
        }
        .clicked();
        match (yes, no) {
            (true, _) => Some(Answer::Yes),
            (_, true) => Some(Answer::No),
            _ => None,
        }
    })
}

/// The picture beside the heading of a sheet.
#[derive(Clone, Copy)]
pub enum Art {
    Sign(&'static str, Color32),
    /// See [`face`].
    Person(u32, Mood),
}

/// The top of a sheet.
pub struct Head<'a> {
    art: Art,
    text: &'a str,
    note: String,
    middle: bool,
}

impl<'a> Head<'a> {
    /// With the usual colour of `glyph`.
    pub fn new(glyph: &'static str, text: &'a str) -> Self {
        Self::colored(glyph, tint(glyph), text)
    }

    pub fn colored(glyph: &'static str, color: Color32, text: &'a str) -> Self {
        Self::with(Art::Sign(glyph, color), text)
    }

    pub fn person(user: u32, mood: Mood, name: &'a str) -> Self {
        Self::with(Art::Person(user, mood), name)
    }

    fn with(art: Art, text: &'a str) -> Self {
        Self {
            art,
            text,
            note: String::new(),
            middle: false,
        }
    }

    /// A smaller line below the heading.
    pub fn note(self, note: impl Into<String>) -> Self {
        Self {
            note: note.into(),
            ..self
        }
    }

    /// Big and in the middle: a person, or a question.
    pub fn middle(self) -> Self {
        Self {
            middle: true,
            ..self
        }
    }

    fn color(&self) -> Color32 {
        match self.art {
            Art::Sign(_, color) => color,
            Art::Person(user, mood) => backdrop(mood.face.unwrap_or(user)),
        }
    }

    /// Where the middle of the picture is, from the top left corner of the sheet.
    fn centre(&self, width: f32) -> Vec2 {
        if self.middle {
            vec2(width / 2.0, 62.0)
        } else {
            vec2(EDGE + 23.0, 46.0)
        }
    }

    /// True if the cross was clicked.
    fn show(&self, ui: &mut Ui) -> bool {
        let top = ui.cursor().min;
        let width = ui.available_width();
        let cross = Rect::from_min_size(top + vec2(width - 30.0, 0.0), Vec2::splat(33.0));
        let art = |ui: &mut Ui, d: f32| match self.art {
            Art::Sign(glyph, color) => {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), Sense::hover());
                emblem(ui.painter(), rect, glyph, color);
            }
            Art::Person(user, mood) => avatar(ui, user, d - 4.0, mood),
        };
        let heading = |size: f32| egui::Label::new(title(self.text).font(semibold(size)));
        if self.middle {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add_space(8.0);
                art(ui, 68.0);
                ui.add_space(4.0);
                ui.add(heading(20.0).selectable(false).wrap());
                if !self.note.is_empty() {
                    ui.add(egui::Label::new(secondary(&self.note)).wrap());
                }
            });
        } else {
            let room = (width - 46.0 - 12.0 - 42.0).max(60.0);
            let p = ui.painter();
            let whole = p.layout_no_wrap(self.text.into(), semibold(18.0), c::TEXT);
            let font = if whole.size().x > room { 15.0 } else { 18.0 };
            ui.horizontal(|ui| {
                ui.set_min_height(48.0);
                ui.spacing_mut().item_spacing.x = 12.0;
                art(ui, 46.0);
                ui.allocate_ui_with_layout(vec2(room, 46.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let lines = if self.note.is_empty() { 23.0 } else { 41.0 };
                    ui.add_space((46.0 - lines) / 2.0);
                    ui.add(heading(font).selectable(false).truncate());
                    if !self.note.is_empty() {
                        ui.add(egui::Label::new(secondary(&self.note)).truncate());
                    }
                });
            });
        }
        // Beside the rest: it takes no room.
        let mut corner = ui.new_child(UiBuilder::new().max_rect(cross));
        round_button(&mut corner, crate::icon::X, 28.0, Tone::Plain)
            .on_hover_text(tr("Close", "Закрыть"))
            .clicked()
    }
}

/// A light on the rounded card `rect`, brightest at `centre` and gone at `reach`.
fn glow(p: &egui::Painter, rect: Rect, centre: egui::Pos2, reach: f32, color: Color32) {
    const RAYS: u32 = 72;
    const RINGS: u32 = 6;
    let radius = f32::from(size::SHEET_RADIUS);
    let inner = rect.shrink(radius);
    let holds = |at: egui::Pos2| inner.distance_to_pos(at) <= radius;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(centre, color.gamma_multiply(0.26));
    for ray in 0..RAYS {
        let angle = std::f32::consts::TAU * ray as f32 / RAYS as f32;
        let along = Vec2::angled(angle);
        // How far it is to the edge of the card.
        let (mut near, mut far) = (0.0, reach);
        if holds(centre + along * reach) {
            near = reach;
        } else {
            for _ in 0..10 {
                let half = f32::midpoint(near, far);
                if holds(centre + along * half) {
                    near = half;
                } else {
                    far = half;
                }
            }
        }
        for ring in 1..=RINGS {
            let r = near.min(reach * ring as f32 / RINGS as f32);
            let left = 1.0 - r / reach;
            let color = color.gamma_multiply(0.26 * left * left);
            mesh.colored_vertex(centre + along * r, color);
        }
    }
    let at = |ray: u32, ring: u32| 1 + (ray % RAYS) * RINGS + ring;
    for ray in 0..RAYS {
        mesh.add_triangle(0, at(ray, 0), at(ray + 1, 0));
        for ring in 1..RINGS {
            let (a, b) = (at(ray, ring - 1), at(ray + 1, ring - 1));
            let (c, d) = (at(ray, ring), at(ray + 1, ring));
            mesh.add_triangle(a, c, d);
            mesh.add_triangle(a, d, b);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

/// A sheet slides up from the bottom. Returns what `add` does and whether the sheet has
/// gone: dismissed with its cross, a swipe down, a click outside or Esc.
pub fn sheet<R>(ui: &Ui, id: &str, head: &Head<'_>, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let (r, _, gone) = sheet_with(ui, id, head, 0.0, add, |_| None);
    (r, gone)
}

/// A sheet that ends with a question: "Cancel" or `yes`. They stay visible however long
/// the rest is. Dismissing the sheet is a "no".
pub fn question<R>(
    ui: &Ui,
    id: &str,
    head: &Head<'_>,
    (yes, danger): (&str, bool),
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, Option<Answer>) {
    let (r, chosen, gone) = sheet_with(ui, id, head, 82.0, add, |ui| answer(ui, yes, danger));
    let yes = chosen.filter(|a| *a == Answer::Yes);
    (r, if gone { Some(Answer::No) } else { yes })
}

/// Between a sheet and what is on it.
const EDGE: f32 = 14.0;
/// Between a sheet and the window.
const AROUND: f32 = 8.0;

/// Where a sheet is between frames.
#[derive(Clone, Copy)]
struct Slide {
    /// The frame it was last drawn in: after a pause it slides in anew.
    frame: u64,
    /// How far below its place.
    offset: f32,
    height: f32,
    leaving: bool,
}

/// `foot_height`: of what `foot` adds.
fn sheet_with<R>(
    ui: &Ui,
    id: &str,
    head: &Head<'_>,
    foot_height: f32,
    add: impl FnOnce(&mut Ui) -> R,
    foot: impl FnOnce(&mut Ui) -> Option<Answer>,
) -> (R, Option<Answer>, bool) {
    let (id, ctx) = (Id::unique(("sheet", id)), ui.ctx());
    let screen = ctx.content_rect();
    let frame = ctx.cumulative_frame_nr();
    let mut slide = ctx
        .data(|d| d.get_temp::<Slide>(id))
        .filter(|s| s.frame + 1 >= frame)
        .unwrap_or(Slide {
            frame,
            // Out of sight until its height is known.
            offset: screen.height(),
            height: 0.0,
            leaving: false,
        });
    slide.frame = frame;

    let head_height = if head.middle { 150.0 } else { 78.0 };
    let rest = head_height + foot_height + EDGE + AROUND + 48.0;
    let tallest = (screen.height() - rest).max(120.0);
    let width = screen.width().min(460.0) - AROUND * 2.0;
    let there = (1.0 - slide.offset / slide.height.max(1.0)).clamp(0.0, 1.0);
    let area = Modal::default_area(id)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, slide.offset - AROUND))
        .constrain(false)
        .fade_in(false);
    let r = Modal::new(id)
        .area(area)
        .backdrop_color(Color32::from_black_alpha((there * 150.0) as u8))
        .frame(
            Frame::new()
                .fill(c::SECTION)
                .stroke(Stroke::new(1.0, c::LINE))
                .corner_radius(size::SHEET_RADIUS)
                .inner_margin(Margin::symmetric(EDGE as i8 - 1, 8)),
        )
        .show(ctx, |ui| {
            ui.set_width(width - EDGE * 2.0);
            // Under everything else: a swipe may start anywhere, clicks still get through.
            let whole = Rect::from_min_size(
                ui.max_rect().min - vec2(EDGE, 9.0),
                vec2(width, slide.height),
            );
            let swipe = ui.interact(whole, id.with("swipe"), Sense::drag());
            let at = whole.min + head.centre(width);
            glow(ui.painter(), whole.shrink(1.0), at, 210.0, head.color());
            let (handle, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_center_size(handle.center(), vec2(38.0, 4.0)),
                2.0,
                c::CONTROL,
            );
            let cross = head.show(ui);
            ui.add_space(10.0);
            let r = ScrollArea::vertical()
                .max_height(tallest)
                // The area offers the height it had before; the content decides instead.
                .min_scrolled_height(tallest)
                .auto_shrink([false, true])
                .show(ui, add)
                .inner;
            let answer = foot(ui);
            if foot_height > 0.0 {
                ui.add_space(4.0);
            }
            (r, answer, swipe, cross)
        });
    let dismissed = r.should_close();
    let (inner, answer, swipe, cross) = r.inner;

    let height = r.response.rect.height();
    // Out of the window.
    let away = height + AROUND;
    if slide.height == 0.0 {
        slide.offset = away;
    }
    slide.height = height;
    slide.leaving |= dismissed || cross || answer == Some(Answer::No);
    if swipe.dragged() && !slide.leaving {
        slide.offset = (slide.offset + swipe.drag_delta().y).max(0.0);
    } else {
        let fast = ctx.input(|i| i.pointer.velocity().y) > 600.0;
        if swipe.drag_stopped() && (slide.offset > height * 0.3 || (fast && slide.offset > 12.0)) {
            slide.leaving = true;
        }
        let target = if slide.leaving { away } else { 0.0 };
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        slide.offset += (target - slide.offset) * (1.0 - (-18.0 * dt).exp());
        if (target - slide.offset).abs() < 1.0 {
            slide.offset = target;
        } else {
            ctx.request_repaint();
        }
    }
    let gone = slide.leaving && slide.offset >= away;
    if gone {
        ctx.data_mut(|d| d.remove::<Slide>(id));
        ctx.request_repaint();
    } else {
        ctx.data_mut(|d| d.insert_temp(id, slide));
    }
    (inner, answer.filter(|_| !slide.leaving), gone)
}

/// Gives a field the same thickness and dark side as the buttons have.
fn thick(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    const DEPTH: f32 = 4.0;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let below = ui.painter().add(egui::Shape::Noop);
        // The cursor shows the focus, not an outline.
        ui.visuals_mut().selection.stroke.width = 0.0;
        let r = add(ui);
        let side = Rect::from_min_max(
            r.rect.min + vec2(0.0, f32::from(size::FIELD_RADIUS)),
            r.rect.max + vec2(0.0, DEPTH),
        );
        let shape = egui::epaint::RectShape::filled(side, size::FIELD_RADIUS, c::BUTTON_SIDE);
        ui.painter().set(below, shape);
        ui.add_space(DEPTH);
        r
    })
    .inner
}

/// One line to type into, `width` wide.
pub fn input(ui: &mut Ui, edit: TextEdit<'_>, width: f32, enabled: bool) -> Response {
    thick(ui, |ui| {
        ui.add_enabled(
            enabled,
            edit.margin(Margin::symmetric(13, 11)).desired_width(width),
        )
    })
}

pub fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    caption(ui, label);
    let edit = TextEdit::singleline(value).hint_text(hint);
    input(ui, edit, f32::INFINITY, true);
    ui.add_space(4.0);
}

/// Pictures to choose one from. Returns the number of the clicked one.
pub fn glyphs(ui: &mut Ui, all: &[&str], chosen: usize) -> Option<usize> {
    const COLUMNS: usize = 8;
    const GAP: f32 = 6.0;
    let width = (ui.available_width() - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let mut clicked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        for (line, row) in all.chunks(COLUMNS).enumerate() {
            ui.horizontal(|ui| {
                for (i, glyph) in row.iter().enumerate() {
                    let i = line * COLUMNS + i;
                    let (_, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
                    let paint = if i == chosen { ORANGE } else { DARK };
                    let face = raised(ui, &resp, 11.0, 3.0, paint, false);
                    ui.painter().text(
                        face.center(),
                        Align2::CENTER_CENTER,
                        glyph,
                        icon(glyph, 17.0),
                        paint.text,
                    );
                    if clickable(resp).clicked() {
                        clicked = Some(i);
                    }
                }
            });
        }
    });
    clicked
}

/// One of `all` to choose, in a row. Returns the one clicked.
pub fn swatches(ui: &mut Ui, all: &[Color32], chosen: usize) -> Option<usize> {
    const GAP: f32 = 6.0;
    let width = (ui.available_width() - GAP * (all.len() - 1) as f32) / all.len() as f32;
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (i, &color) in all.iter().enumerate() {
            let (_, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
            let paint = Paint {
                face: color,
                hover: color,
                side: color.lerp_to_gamma(c::BLACK, 0.45),
                text: c::TEXT,
            };
            let face = raised(ui, &resp, 11.0, 3.0, paint, false);
            if i == chosen {
                let p = ui.painter();
                p.circle_filled(face.center(), 7.0, c::BLACK);
                p.circle_filled(face.center(), 4.5, c::TEXT);
            }
            if clickable(resp).clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

/// A list to choose from, looking like the other fields.
pub fn choice(ui: &mut Ui, shown: &str, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), size::BUTTON_HEIGHT);
    let (_, resp) = ui.allocate_exact_size(size, Sense::click());
    let paint = Paint {
        face: c::RAISED,
        ..DARK
    };
    let radius = f32::from(size::FIELD_RADIUS);
    let face = raised(
        ui,
        &resp,
        radius,
        4.0,
        paint,
        egui::Popup::is_id_open(ui.ctx(), resp.id.with("list")),
    );
    let mut job =
        egui::text::LayoutJob::simple_singleline(shown.to_owned(), regular(14.0), c::TEXT);
    job.wrap = egui::text::TextWrapping::truncate_at_width(face.width() - 48.0);
    let galley = ui.painter().layout_job(job);
    let at = face.left_center() + vec2(13.0, -galley.size().y / 2.0);
    ui.painter().galley(at, galley, c::TEXT);
    ui.painter().text(
        face.right_center() - vec2(18.0, 0.0),
        Align2::CENTER_CENTER,
        crate::icon::CARET_DOWN,
        icon(crate::icon::CARET_DOWN, 13.0),
        c::TEXT_SECONDARY,
    );
    list(&resp, add);
}

/// The list that opens when `resp` is clicked.
fn list(resp: &Response, add: impl FnOnce(&mut Ui)) {
    let width = resp.rect.width() - 16.0;
    egui::Popup::menu(&clickable(resp.clone()))
        .id(resp.id.with("list"))
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            ScrollArea::vertical().max_height(220.0).show(ui, add);
        });
}

/// A line of a [`group`] with a list to choose from: what it is, and below it what is chosen.
pub fn pick(ui: &mut Ui, glyph: &str, name: &str, shown: &str, add: impl FnOnce(&mut Ui)) {
    divide(ui);
    let size = vec2(ui.available_width(), 58.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let sunk = lit(ui, rect, &resp);
    let p = ui.painter();
    let left = rect.left() + 12.0 + sunk;
    let tile = egui::pos2(left + 16.0, rect.center().y);
    sign(p, tile, 32.0, glyph, tint(glyph));
    let room = rect.width() - 12.0 - 32.0 - 12.0 - 34.0;
    for (text, font, color, y) in [
        (name, regular(12.0), c::TEXT_SECTION, -11.0),
        (shown, regular(15.0), c::TEXT, 8.0),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = p.layout_job(job);
        let at = egui::pos2(left + 44.0, rect.center().y + y - galley.size().y / 2.0);
        p.galley(at, galley, color);
    }
    p.text(
        rect.right_center() - vec2(20.0, 0.0),
        Align2::CENTER_CENTER,
        crate::icon::CARET_DOWN,
        icon(crate::icon::CARET_DOWN, 13.0),
        c::GREY,
    );
    list(&resp, add);
}

/// One line of a list in [`choice`].
pub fn option(ui: &mut Ui, text: &str, chosen: bool) -> Response {
    row(ui, 34.0, |ui| {
        let color = if chosen { c::ACCENT } else { c::TEXT };
        let text = RichText::new(text).font(regular(14.0)).color(color);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if chosen {
                ui.label(glyph(crate::icon::CHECK_CIRCLE, 17.0, c::ACCENT));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate());
            });
        });
    })
}

/// A setting that is on or off, a line of a [`group`].
pub fn switch(ui: &mut Ui, on: &mut bool, text: &str) {
    const KNOB: Vec2 = vec2(42.0, 24.0);
    divide(ui);
    let width = ui.available_width();
    let room = width - 14.0 - 10.0 - KNOB.x - 14.0;
    let text_shape = ui
        .painter()
        .layout(text.to_owned(), regular(14.0), c::TEXT, room);
    let height = (text_shape.size().y + 20.0).max(46.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let sunk = lit(ui, rect, &resp);
    let t = ui
        .ctx()
        .animate_bool_with_time(ui.scope_id().with(text), *on, 0.1);
    let p = ui.painter();
    let at = rect.left_center() + vec2(14.0 + sunk, -text_shape.size().y / 2.0);
    p.galley(at, text_shape, c::TEXT);
    let knob = Rect::from_center_size(
        rect.right_center() - vec2(14.0 + sunk + KNOB.x / 2.0, 0.0),
        KNOB,
    );
    let (track, side) = if *on {
        (c::ACCENT, c::ACCENT_DEEP)
    } else {
        (c::CONTROL, c::BUTTON_SIDE)
    };
    p.rect_filled(knob, 12.0, side);
    p.rect_filled(knob.with_max_y(knob.bottom() - 2.0), 11.0, track);
    let x = egui::lerp(knob.left() + 11.0..=knob.right() - 11.0, t);
    p.circle_filled(egui::pos2(x, knob.center().y - 1.0), 8.0, c::TEXT);
    if clickable(resp).clicked() {
        *on = !*on;
    }
}

const TRACK: f32 = 12.0;

/// The track of a slider or a meter, filled up to `at`.
fn track(ui: &Ui, rect: Rect, at: f32, fill: Color32) {
    let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), TRACK));
    let p = ui.painter();
    p.rect_filled(bar, TRACK / 2.0, c::GROUP_SIDE);
    let full = bar.with_max_x(egui::lerp(bar.x_range(), at));
    if full.width() >= TRACK {
        p.rect_filled(full, TRACK / 2.0, fill);
    }
}

/// How loud the microphone is, 0 to 1.
pub fn meter(ui: &mut Ui, level: f32) {
    let size = vec2(ui.available_width(), 28.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    track(ui, rect, level, c::GREEN);
}

/// A value from 0 to 1. With `level` the track shows that instead, and the knob is the
/// mark it is compared with.
pub fn slider(ui: &mut Ui, value: &mut f32, level: Option<f32>) -> Response {
    const KNOB: f32 = 11.0;
    let size = vec2(ui.available_width(), 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    // The knob stays inside at both ends.
    let run = rect.shrink2(vec2(KNOB, 0.0));
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.dragged() || resp.clicked())
    {
        *value = ((p.x - run.left()) / run.width()).clamp(0.0, 1.0);
    }
    let x = egui::lerp(run.x_range(), *value);
    match level {
        Some(l) => {
            let heard = egui::lerp(run.x_range(), l);
            let fill = if l >= *value { c::GREEN } else { c::CONTROL };
            track(ui, rect, (heard - rect.left()) / rect.width(), fill);
        }
        None => track(ui, rect, (x - rect.left()) / rect.width(), c::ACCENT),
    }
    let at = egui::pos2(x, rect.center().y);
    let p = ui.painter();
    p.circle_filled(at + vec2(0.0, 2.0), KNOB, c::BLACK);
    p.circle_filled(at, KNOB, c::TEXT);
    clickable(resp)
}

pub fn enter_pressed(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Enter))
}

/// The logo's mark, at the exact size of its pixels.
pub fn logo(ui: &mut Ui, d: f32) {
    let ppp = ui.pixels_per_point();
    let side = (d * ppp).round();
    let id = Id::unique(("logo", side as u32));
    let texture = ui.data_mut(|m| m.get_temp::<egui::TextureHandle>(id));
    let texture = texture.unwrap_or_else(|| {
        let (rgba, n) = crate::tray::icon_rgba(false, side as u32);
        let image = egui::ColorImage::from_rgba_unmultiplied([n as usize; 2], &rgba);
        let t = ui
            .ctx()
            .load_texture("logo", image, egui::TextureOptions::NEAREST);
        ui.data_mut(|m| m.insert_temp(id, t.clone()));
        t
    });
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), Sense::hover());
    let min = (rect.min.to_vec2() * ppp).round() / ppp;
    ui.painter().image(
        texture.id(),
        Rect::from_min_size(min.to_pos2(), Vec2::splat(side / ppp)),
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub fn title(text: &str) -> RichText {
    RichText::new(text).font(semibold(15.0)).color(c::TEXT)
}

pub fn secondary(text: &str) -> RichText {
    RichText::new(text)
        .font(regular(13.0))
        .color(c::TEXT_SECONDARY)
}

pub fn glyph(g: &str, size: f32, color: Color32) -> RichText {
    RichText::new(g).font(icon(g, size)).color(color)
}
