//! Who is talking, over a game or another program (ADR-0019): a small window of its own that
//! cannot be clicked and never takes the focus. Nothing is put into the other program.

use egui::{Color32, Context, Rect, Vec2, pos2, vec2};

use crate::config::Corner;
use crate::platform::{Floating, Front};
use crate::raster::{Painter, Target};
use crate::theme::{self, c, regular};
use crate::widgets::{self, Mood};

/// Most people shown at a time.
pub const MOST: usize = 10;
const ROW: f32 = 36.0;
const PLATE: f32 = 30.0;
const FACE: f32 = 26.0;
const WIDEST_NAME: f32 = 150.0;
/// Distance to the edges of the screen.
const MARGIN: f32 = 12.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// See [`widgets::face`].
    pub face: u32,
    pub name: String,
    pub talking: bool,
    pub shouting: bool,
    pub muted: bool,
}

/// Pixels with premultiplied alpha, `0xAARRGGBB`.
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

pub struct Overlay {
    window: Floating,
    artist: Artist,
    /// What is on the screen; nothing while hidden.
    shown: Option<(Vec<Person>, Corner, Front)>,
}

impl Overlay {
    pub fn new() -> Option<Self> {
        Some(Self {
            window: Floating::new()?,
            artist: Artist::new(),
            shown: None,
        })
    }

    /// Shows these people in a corner of the screen where the user is working. Hidden if
    /// there are none, or if that is our own window.
    pub fn update(&mut self, people: Vec<Person>, corner: Corner) {
        let front = Front::now().filter(|f| !f.ours && !people.is_empty());
        let Some(front) = front else {
            if self.shown.take().is_some() {
                self.window.hide();
            }
            return;
        };
        let next = (people, corner, front);
        if self.shown.as_ref() == Some(&next) {
            return;
        }
        let picture = self.artist.draw(&next.0, corner.right(), next.2.scale);
        let (width, height) = (picture.width as i32, picture.height as i32);
        let (left, top, right, bottom) = next.2.area;
        let margin = (MARGIN * next.2.scale) as i32;
        let at = (
            if corner.right() {
                right - margin - width
            } else {
                left + margin
            },
            if corner.bottom() {
                bottom - margin - height
            } else {
                top + margin
            },
        );
        self.window.show(at, (width, height), &picture.pixels);
        self.shown = Some(next);
    }
}

struct Artist {
    ctx: Context,
    painter: Painter,
    scale: f32,
}

impl Artist {
    fn new() -> Self {
        let ctx = Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            painter: Painter::default(),
            scale: 0.0,
        }
    }

    fn draw(&mut self, people: &[Person], right: bool, scale: f32) -> Picture {
        let size = vec2(
            PLATE + WIDEST_NAME + 16.0,
            ROW * people.len().min(MOST) as f32,
        );
        // egui applies another scale from the next pass on.
        let passes = if self.scale == scale { 1 } else { 2 };
        self.scale = scale;
        self.ctx.set_pixels_per_point(scale);
        let mut shapes = Vec::new();
        for _ in 0..passes {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..egui::RawInput::default()
            };
            let out = self.ctx.run_ui(input, |ui| {
                for (i, person) in people.iter().take(MOST).enumerate() {
                    line(ui.painter(), person, i as f32 * ROW, size, right);
                }
            });
            shapes = self.ctx.tessellate(out.shapes, scale);
            self.painter.update(out.textures_delta);
        }
        let (width, height) = (
            (size.x * scale).ceil() as usize,
            (size.y * scale).ceil() as usize,
        );
        let on = |background: u32| {
            let mut pixels = vec![background; width * height];
            let mut target = Target {
                pixels: &mut pixels,
                width,
                height,
            };
            self.painter.paint(&mut target, scale, &shapes);
            pixels
        };
        // The painter knows no transparency of the whole; it shows in how much of the
        // background is left. On black only the picture's own light remains.
        let mut pixels = on(0);
        for (p, white) in pixels.iter_mut().zip(on(0x00FF_FFFF)) {
            *p = with_alpha(*p, white);
        }
        Picture {
            width,
            height,
            pixels,
        }
    }
}

/// The premultiplied colour of what looks like `black` on black and like `white` on white.
fn with_alpha(black: u32, white: u32) -> u32 {
    let [_, r, g, b] = black.to_be_bytes();
    let through = white.to_be_bytes()[2].saturating_sub(g);
    // Rounding must not make a colour lighter than its alpha allows.
    let alpha = (255 - through).max(r).max(g).max(b);
    u32::from_be_bytes([alpha, r, g, b])
}

fn line(p: &egui::Painter, person: &Person, top: f32, size: Vec2, right: bool) {
    let color = if person.talking {
        c::TEXT
    } else {
        c::TEXT_SECONDARY
    };
    let mut job =
        egui::text::LayoutJob::simple_singleline(person.name.clone(), regular(14.0), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(WIDEST_NAME);
    let name = p.layout_job(job);
    let width = PLATE + name.size().x + 14.0;
    let left = if right { size.x - width - 2.0 } else { 2.0 };
    let plate = Rect::from_min_size(pos2(left, top + (ROW - PLATE) / 2.0), vec2(width, PLATE));
    p.rect_filled(plate, PLATE / 2.0, Color32::from_black_alpha(200));
    if person.talking {
        let ring = egui::Stroke::new(1.5, if person.shouting { c::RED } else { c::ACCENT });
        p.rect_stroke(plate, PLATE / 2.0, ring, egui::StrokeKind::Inside);
    }
    let mood = Mood {
        // The plate has a ring for it.
        voice: 0.0,
        muted: person.muted,
        face: Some(person.face),
    };
    let face = pos2(plate.left() + PLATE / 2.0 + 1.0, plate.center().y);
    widgets::face(p, face, FACE - 4.0, person.face, mood);
    let at = pos2(
        plate.left() + PLATE + 2.0,
        plate.center().y - name.size().y / 2.0,
    );
    p.galley(at, name, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_is_what_the_background_shows_through() {
        assert_eq!(with_alpha(0, 0x00FF_FFFF), 0);
        assert_eq!(with_alpha(0x0012_3456, 0x0012_3456), 0xFF12_3456);
        // Half black.
        assert_eq!(with_alpha(0, 0x007F_7F7F), 0x8000_0000);
    }

    #[test]
    fn the_picture_is_see_through_beside_the_names() {
        let person = |name: &str, talking| Person {
            face: 4,
            name: name.into(),
            talking,
            shouting: false,
            muted: false,
        };
        let people = [person("Mia", true), person(&"long ".repeat(20), false)];
        for right in [false, true] {
            for scale in [1.0, 1.5] {
                let p = Artist::new().draw(&people, right, scale);
                assert_eq!(p.pixels.len(), p.width * p.height);
                let alpha = |x: usize, y: usize| p.pixels[y * p.width + x] >> 24;
                let middle = (ROW / 2.0 * scale) as usize;
                let (near, far) = if right {
                    (p.width - 1 - (8.0 * scale) as usize, 2)
                } else {
                    ((8.0 * scale) as usize, p.width - 3)
                };
                assert!(alpha(near, middle) >= 165, "{right} {scale}");
                assert_eq!(alpha(far, middle), 0, "{right} {scale}");
                // Premultiplied: no colour is stronger than its alpha.
                assert!(p.pixels.iter().all(|v| {
                    let [a, r, g, b] = v.to_be_bytes();
                    r <= a && g <= a && b <= a
                }));
            }
        }
    }
}
