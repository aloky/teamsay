//! Draws egui's triangles into a pixel buffer on the CPU (ADR-0016).
//!
//! The window is small and mostly still, so the processor needs a millisecond or two per
//! frame, while loading a graphics driver would cost more memory than all of TeamSay.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, Vertex};
use egui::{Color32, ColorImage, TextureId, TexturesDelta};

/// Vertices are snapped to 1/256 of a pixel; edges are then exact, and triangles that
/// share an edge never both cover a pixel on it.
const SUB: i64 = 256;

#[derive(Default)]
pub struct Painter {
    textures: HashMap<TextureId, Arc<ColorImage>>,
}

/// `0x00RRGGBB` pixels, as the window takes them.
pub struct Target<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy)]
struct Clip {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Painter {
    /// Applies new textures (the glyph atlas mostly); call before [`Self::paint`].
    pub fn update(&mut self, mut delta: TexturesDelta) {
        for (id, images) in delta.set.drain() {
            for d in images {
                let ImageData::Color(image) = d.image;
                let Some([x, y]) = d.pos else {
                    self.textures.insert(id, image);
                    continue;
                };
                let Some(whole) = self.textures.get_mut(&id).map(Arc::make_mut) else {
                    continue;
                };
                let (w, stride) = (image.width(), whole.width());
                for (row, line) in image.pixels().chunks_exact(w.max(1)).enumerate() {
                    let at = (y + row) * stride + x;
                    if let Some(to) = whole.pixels_mut().get_mut(at..at + w) {
                        to.copy_from_slice(line);
                    }
                }
            }
        }
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    pub fn paint(
        &self,
        target: &mut Target<'_>,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
    ) {
        for p in primitives {
            let Primitive::Mesh(mesh) = &p.primitive else {
                continue;
            };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let r = p.clip_rect * pixels_per_point;
            let clip = Clip {
                x0: (r.min.x.round() as i64).max(0),
                y0: (r.min.y.round() as i64).max(0),
                x1: (r.max.x.round() as i64).min(target.width as i64),
                y1: (r.max.y.round() as i64).min(target.height as i64),
            };
            if clip.x0 < clip.x1 && clip.y0 < clip.y1 {
                paint_mesh(target, clip, pixels_per_point, mesh, texture);
            }
        }
    }
}

fn paint_mesh(target: &mut Target<'_>, clip: Clip, ppp: f32, mesh: &Mesh, texture: &ColorImage) {
    for t in mesh.indices.as_chunks::<3>().0 {
        let [Some(a), Some(b), Some(c)] = [t[0], t[1], t[2]].map(|i| mesh.vertices.get(i as usize))
        else {
            continue;
        };
        triangle(target, clip, ppp, [a, b, c], texture);
    }
}

/// Twice the signed area of `a b p`; positive if `p` is to the right of `a b` on the screen.
fn edge(a: [i64; 2], b: [i64; 2], p: [i64; 2]) -> i64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn triangle(
    target: &mut Target<'_>,
    clip: Clip,
    ppp: f32,
    mut v: [&Vertex; 3],
    texture: &ColorImage,
) {
    if v.iter().all(|v| v.color == Color32::TRANSPARENT) {
        return;
    }
    let snap = |v: &Vertex| [v.pos.x, v.pos.y].map(|c| (c * ppp * SUB as f32).round() as i64);
    let mut p = v.map(snap);
    let mut area = edge(p[0], p[1], p[2]);
    if area == 0 {
        return;
    }
    if area < 0 {
        v.swap(1, 2);
        p.swap(1, 2);
        area = -area;
    }

    // Pixels whose centres may be inside.
    let bounds = |axis: usize, from: i64, to: i64| {
        let c = p.map(|p| p[axis]);
        let min = c[0].min(c[1]).min(c[2]);
        let max = c[0].max(c[1]).max(c[2]);
        (
            ((min + SUB / 2 - 1).div_euclid(SUB)).max(from),
            ((max - SUB / 2).div_euclid(SUB) + 1).min(to),
        )
    };
    let (x0, x1) = bounds(0, clip.x0, clip.x1);
    let (y0, y1) = bounds(1, clip.y0, clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    // Edge `i` is opposite vertex `i`; its value over `area` is that vertex's weight.
    let ends = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
    let step = ends.map(|(a, b)| -(b[1] - a[1]) * SUB);
    // A pixel exactly on an edge belongs to the triangle below or to the right of it.
    let bias = ends.map(|(a, b)| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        i64::from(!(dy < 0 || (dy == 0 && dx > 0)))
    });

    let fill = Fill::new(v, texture);
    let area = area as f32;
    let slope = step.map(|s| s as f32 / area);
    for y in y0..y1 {
        let centre = [x0 * SUB + SUB / 2, y * SUB + SUB / 2];
        let at = ends.map(|(a, b)| edge(a, b, centre));
        // How far along the row all three edges stay on the inner side.
        let (mut from, mut to) = (0, x1 - x0);
        for i in 0..3 {
            let value = at[i] - bias[i];
            match step[i] {
                0 if value < 0 => to = 0,
                0 => {}
                s if s > 0 => from = from.max((-value + s - 1).div_euclid(s)),
                s => to = to.min(value.div_euclid(-s) + 1),
            }
        }
        if from >= to {
            continue;
        }
        let row = y as usize * target.width;
        let span = row + (x0 + from) as usize..row + (x0 + to) as usize;
        let weight = |i: usize| at[i] as f32 / area + slope[i] * from as f32;
        let Some(pixels) = target.pixels.get_mut(span) else {
            continue;
        };
        fill.span(pixels, [weight(0), weight(1), weight(2)], slope, texture);
    }
}

/// How the pixels of one triangle get their colour.
enum Fill {
    Solid(Color32),
    /// Vertex colours, premultiplied RGBA: the soft edges of shapes.
    Blend([[f32; 4]; 3]),
    /// Texels tinted by one colour: glyphs and images, drawn at their own size.
    Texture {
        uv: [[f32; 2]; 3],
        tint: Color32,
    },
}

impl Fill {
    fn new(v: [&Vertex; 3], texture: &ColorImage) -> Self {
        let color = v[0].color;
        if v.iter().any(|x| x.uv != v[0].uv) {
            let size = texture.resolution().map(|s| s as f32);
            Self::Texture {
                uv: v.map(|v| [v.uv.x * size[0], v.uv.y * size[1]]),
                tint: color,
            }
        } else if v.iter().all(|x| x.color == color) {
            Self::Solid(color)
        } else {
            Self::Blend(v.map(|v| v.color.to_array().map(f32::from)))
        }
    }

    /// `weight` of each vertex at the first pixel, `slope` per pixel to the right.
    fn span(&self, pixels: &mut [u32], weight: [f32; 3], slope: [f32; 3], texture: &ColorImage) {
        match self {
            Self::Solid(color) if color.a() == 255 => pixels.fill(pack(*color)),
            Self::Solid(color) => {
                for p in pixels {
                    *p = over(*color, *p);
                }
            }
            Self::Blend(colors) => {
                let mix = |w: [f32; 3]| -> [f32; 4] {
                    std::array::from_fn(|i| (0..3).map(|k| w[k] * colors[k][i]).sum())
                };
                let (mut color, by) = (mix(weight), mix(slope));
                for p in pixels {
                    let [r, g, b, a] = color.map(|c| (c + 0.5) as u8);
                    *p = over(Color32::from_rgba_premultiplied(r, g, b, a), *p);
                    for (c, d) in color.iter_mut().zip(by) {
                        *c += d;
                    }
                }
            }
            Self::Texture { uv, tint } => {
                let mix = |w: [f32; 3]| -> [f32; 2] {
                    std::array::from_fn(|i| (0..3).map(|k| w[k] * uv[k][i]).sum())
                };
                let ([mut x, mut y], [dx, dy]) = (mix(weight), mix(slope));
                let [w, h] = texture.resolution();
                let texels = texture.pixels();
                for p in pixels {
                    let at = (y as usize).min(h - 1) * w + (x as usize).min(w - 1);
                    let texel = texels[at];
                    if texel != Color32::TRANSPARENT {
                        *p = over(*tint * texel, *p);
                    }
                    x += dx;
                    y += dy;
                }
            }
        }
    }
}

pub fn pack(c: Color32) -> u32 {
    u32::from_be_bytes([0, c.r(), c.g(), c.b()])
}

/// Premultiplied `c` over an opaque pixel, in gamma space as egui expects.
fn over(c: Color32, below: u32) -> u32 {
    let keep = 255 - u32::from(c.a());
    let [_, r, g, b] = below.to_be_bytes();
    let mix = |c: u8, b: u8| (u32::from(c) + (u32::from(b) * keep + 127) / 255).min(255);
    mix(c.r(), r) << 16 | mix(c.g(), g) << 8 | mix(c.b(), b)
}

#[cfg(test)]
mod tests {
    use egui::epaint::Mesh;
    use egui::{Rect, pos2};

    use super::*;

    const W: usize = 16;

    fn paint(mesh: Mesh, clip: Rect, image: ColorImage) -> Vec<u32> {
        let mut painter = Painter::default();
        painter
            .textures
            .insert(TextureId::default(), Arc::new(image));
        let mut pixels = vec![0; W * W];
        let mut target = Target {
            pixels: &mut pixels,
            width: W,
            height: W,
        };
        let p = ClippedPrimitive {
            clip_rect: clip,
            primitive: Primitive::Mesh(mesh),
        };
        painter.paint(&mut target, 1.0, &[p]);
        pixels
    }

    fn all() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(W as f32, W as f32))
    }

    fn white() -> ColorImage {
        ColorImage::filled([1, 1], Color32::WHITE)
    }

    #[test]
    fn a_fan_covers_each_pixel_once() {
        // Half-transparent triangles around a point: a pixel on a shared edge painted
        // twice or not at all would differ from the rest.
        let half = Color32::from_rgba_premultiplied(100, 0, 0, 128);
        let mut mesh = Mesh::default();
        let centre = pos2(7.5, 7.5);
        mesh.colored_vertex(centre, half);
        let rim = [
            (0.0, 0.0),
            (7.5, 0.0),
            (16.0, 0.0),
            (16.0, 7.5),
            (16.0, 16.0),
            (3.0, 16.0),
            (0.0, 16.0),
            (0.0, 5.0),
        ];
        for (x, y) in rim {
            mesh.colored_vertex(pos2(x, y), half);
        }
        let n = rim.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
        assert_eq!(paint(mesh, all(), white()), vec![0x0064_0000; W * W]);
    }

    #[test]
    fn the_clip_rectangle_holds() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(-50.0, -50.0), pos2(90.0, 90.0)),
            Color32::WHITE,
        );
        let out = paint(
            mesh,
            Rect::from_min_max(pos2(2.0, 3.0), pos2(5.0, 4.0)),
            white(),
        );
        let lit: Vec<usize> = (0..W * W).filter(|i| out[*i] != 0).collect();
        assert_eq!(lit, [3 * W + 2, 3 * W + 3, 3 * W + 4]);
    }

    #[test]
    fn glyphs_keep_their_pixels() {
        let mut image = ColorImage::filled([W, W], Color32::TRANSPARENT);
        for i in 0..W * W {
            if i % 3 == 0 {
                image.pixels_mut()[i] = Color32::WHITE;
            }
        }
        let mut mesh = Mesh::default();
        let part = |x: f32, y: f32| Rect::from_min_max(pos2(x, y), pos2(x + 9.0, y + 7.0));
        let from = part(2.0, 3.0);
        let uv = Rect::from_min_max(
            (from.min.to_vec2() / W as f32).to_pos2(),
            (from.max.to_vec2() / W as f32).to_pos2(),
        );
        mesh.add_rect_with_uv(part(4.0, 5.0), uv, Color32::from_rgb(1, 2, 3));
        let out = paint(mesh, all(), image.clone());
        for y in 0..7 {
            for x in 0..9 {
                let lit = image.pixels()[(y + 3) * W + x + 2] == Color32::WHITE;
                let want = if lit { 0x0001_0203 } else { 0 };
                assert_eq!(out[(y + 5) * W + x + 4], want, "{x} {y}");
            }
        }
    }

    #[test]
    fn soft_edges_go_from_one_colour_to_the_other() {
        let mut mesh = Mesh::default();
        for (x, y, c) in [
            (0.0, 0.0, Color32::TRANSPARENT),
            (16.0, 0.0, Color32::WHITE),
            (16.0, 16.0, Color32::WHITE),
            (0.0, 16.0, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(pos2(x, y), c);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        let out = paint(mesh, all(), white());
        for row in out.chunks(W) {
            assert!(row.is_sorted());
            assert!(row[0] & 0xff < 16 && row[W - 1] & 0xff > 239);
        }
    }
}
