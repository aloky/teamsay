//! Draws egui's triangles into a pixel buffer on the CPU (ADR-0016).
//!
//! The window is small and mostly still, so the processor needs a millisecond or two per
//! frame, while loading a graphics driver would cost more memory than all of TeamSay.
//! Where the picture is the same as in the frame before, nothing is drawn.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, Vertex};
use egui::{Color32, ColorImage, TextureId, TexturesDelta};

/// Vertices are snapped to 1/256 of a pixel; edges are then exact, and triangles that
/// share an edge never both cover a pixel on it.
const SUB: i64 = 256;

/// Triangles up to this width in pixels are searched pixel by pixel.
const NARROW: i64 = 12;

/// The picture is compared in squares of this many pixels.
const TILE: usize = 32;

#[derive(Default)]
pub struct Painter {
    textures: HashMap<TextureId, Arc<ColorImage>>,
    /// A texture is not what it was in the last frame.
    repainted: bool,
    /// What the last frame drew in each square, as one number, and how large it was.
    tiles: Vec<u64>,
    size: (usize, usize),
}

/// `0x00RRGGBB` pixels, as the window takes them.
pub struct Target<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

/// Put into an [`egui::PaintCallback`]: blurs what its rectangle shows so far.
pub struct Frost {
    /// The part of the height, from above, in which it grows from nothing to all.
    pub ramp: f32,
    /// What it fades into further down, so that text on it can be read.
    pub tint: Color32,
}

/// Points that become one square of the small picture that is blurred.
const GRAIN: f32 = 3.0;
/// How far the blur reaches, in these squares.
const REACH: usize = 6;
/// The part of the height at which only the tint is left.
const GONE: f32 = 0.85;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Clip {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Painter {
    /// Applies new textures (the glyph atlas mostly); call before [`Self::paint`].
    pub fn update(&mut self, mut delta: TexturesDelta) {
        self.repainted |= !delta.set.is_empty();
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

    /// Draws the frame on `background`. `kept`: `target` still holds the last one, so only
    /// what is different is drawn.
    pub fn paint(
        &mut self,
        target: &mut Target<'_>,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
        background: Color32,
        kept: bool,
    ) {
        let size = (target.width, target.height);
        let tiles = tiles(size, pixels_per_point, primitives);
        let whole = !kept || self.repainted || self.size != size;
        let parts = if whole {
            vec![Clip {
                x0: 0,
                y0: 0,
                x1: size.0 as i64,
                y1: size.1 as i64,
            }]
        } else {
            let mut parts = changed(&self.tiles, &tiles, size);
            // A blur needs everything below it drawn anew.
            for (blur, _) in frosts(size, pixels_per_point, primitives) {
                let mut whole = blur;
                let before = parts.len();
                parts.retain(|p| {
                    let apart = !p.meets(blur);
                    if !apart {
                        whole = whole.with(*p);
                    }
                    apart
                });
                if parts.len() < before {
                    parts.push(whole);
                }
            }
            parts
        };
        (self.tiles, self.size, self.repainted) = (tiles, size, false);
        for part in parts {
            for y in part.y0..part.y1 {
                let row = y as usize * target.width;
                target.pixels[row + part.x0 as usize..row + part.x1 as usize]
                    .fill(pack(background));
            }
            self.paint_part(target, part, pixels_per_point, primitives);
        }
    }

    fn paint_part(
        &self,
        target: &mut Target<'_>,
        part: Clip,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
    ) {
        let size = (target.width, target.height);
        for p in primitives {
            let Primitive::Mesh(mesh) = &p.primitive else {
                for (blur, f) in frosts(size, pixels_per_point, std::slice::from_ref(p)) {
                    if part.meets(blur) {
                        frost(target, blur, pixels_per_point, f);
                    }
                }
                continue;
            };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            if let Some(clip) = part.within(p.clip_rect * pixels_per_point) {
                paint_mesh(target, clip, pixels_per_point, mesh, texture);
            }
        }
    }
}

impl Clip {
    fn meets(self, other: Self) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    /// The smallest one with both in it.
    fn with(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// The part of it inside of `r`, if there is any.
    fn within(self, r: egui::Rect) -> Option<Self> {
        let clip = Self {
            x0: (r.min.x.round() as i64).max(self.x0),
            y0: (r.min.y.round() as i64).max(self.y0),
            x1: (r.max.x.round() as i64).min(self.x1),
            y1: (r.max.y.round() as i64).min(self.y1),
        };
        (clip.x0 < clip.x1 && clip.y0 < clip.y1).then_some(clip)
    }
}

/// All blurs of a frame and where they are.
fn frosts(
    (width, height): (usize, usize),
    ppp: f32,
    primitives: &[ClippedPrimitive],
) -> impl Iterator<Item = (Clip, &Frost)> {
    primitives.iter().filter_map(move |p| {
        let Primitive::Callback(c) = &p.primitive else {
            return None;
        };
        let whole = Clip {
            x0: 0,
            y0: 0,
            x1: width as i64,
            y1: height as i64,
        };
        let clip = whole.within(p.clip_rect.intersect(c.rect) * ppp)?;
        Some((clip, c.callback.downcast_ref::<Frost>()?))
    })
}

/// Blurs one part of the picture: makes it small, blurs that and draws it large again.
fn frost(target: &mut Target<'_>, at: Clip, ppp: f32, f: &Frost) {
    type Rgb = [f32; 3];
    let grain = ((GRAIN * ppp).round() as usize).max(1);
    let (left, top) = (at.x0 as usize, at.y0 as usize);
    let (width, height) = ((at.x1 - at.x0) as usize, (at.y1 - at.y0) as usize);
    let (w, h) = (width.div_ceil(grain), height.div_ceil(grain));
    let rgb = |p: u32| -> Rgb {
        let [_, r, g, b] = p.to_be_bytes();
        [r, g, b].map(f32::from)
    };
    let mut small = vec![[0.0f32; 3]; w * h];
    let mut count = vec![0.0f32; w * h];
    for y in 0..height {
        let row = (top + y) * target.width + left;
        for (x, p) in target.pixels[row..row + width].iter().enumerate() {
            let i = y / grain * w + x / grain;
            for (sum, c) in small[i].iter_mut().zip(rgb(*p)) {
                *sum += c;
            }
            count[i] += 1.0;
        }
    }
    for (s, n) in small.iter_mut().zip(count) {
        *s = s.map(|c| c / n);
    }
    // First along the rows, then along the columns. The edges go on outside.
    let bell: Vec<f32> = (0..=2 * REACH)
        .map(|i| {
            let far = (i as f32 - REACH as f32) / (REACH as f32 / 2.2);
            (-0.5 * far * far).exp()
        })
        .collect();
    let all: f32 = bell.iter().sum();
    let blur = |from: &[Rgb], n: usize, place: &dyn Fn(usize, usize) -> usize, lines: usize| {
        let mut to = vec![[0.0f32; 3]; from.len()];
        for line in 0..lines {
            for i in 0..n {
                let mut sum = [0.0f32; 3];
                for (k, weight) in bell.iter().enumerate() {
                    let near = (i + k).saturating_sub(REACH).min(n - 1);
                    for (s, c) in sum.iter_mut().zip(from[place(line, near)]) {
                        *s += weight * c;
                    }
                }
                to[place(line, i)] = sum.map(|c| c / all);
            }
        }
        to
    };
    let small = blur(&small, w, &|line, i| line * w + i, h);
    let small = blur(&small, h, &|line, i| i * w + line, w);

    // Between which two squares a pixel is, and how far from the first.
    let between = |i: usize, n: usize| {
        let at = ((i as f32 + 0.5) / grain as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let first = at as usize;
        (first, (first + 1).min(n - 1), at.fract())
    };
    let columns: Vec<_> = (0..width).map(|x| between(x, w)).collect();
    let tint = [f.tint.r(), f.tint.g(), f.tint.b()].map(f32::from);
    for y in 0..height {
        let (above, below, down) = between(y, h);
        let done = (y as f32 / (f.ramp * height as f32).max(1.0)).min(1.0);
        let much = done * done * (3.0 - 2.0 * done);
        let faded = (y as f32 / (GONE * height as f32).max(1.0)).min(1.0);
        let row = (top + y) * target.width + left;
        for (p, &(a, b, right)) in target.pixels[row..row + width].iter_mut().zip(&columns) {
            let old = rgb(*p);
            let new: [u8; 3] = std::array::from_fn(|i| {
                let line = |y: usize| {
                    let (a, b) = (small[y * w + a][i], small[y * w + b][i]);
                    a + (b - a) * right
                };
                let (a, b) = (line(above), line(below));
                let soft = a + (b - a) * down;
                let soft = soft + (tint[i] - soft) * faded;
                (old[i] + (soft - old[i]) * much + 0.5) as u8
            });
            *p = u32::from_be_bytes([0, new[0], new[1], new[2]]);
        }
    }
}

/// One number made of two; the order counts.
fn stir(a: u64, b: u64) -> u64 {
    (a.rotate_left(23) ^ b).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// A number for every square that says what is drawn there: which triangles, in which order.
fn tiles((width, height): (usize, usize), ppp: f32, primitives: &[ClippedPrimitive]) -> Vec<u64> {
    let across = width.div_ceil(TILE);
    let mut tiles = vec![ppp.to_bits().into(); across * height.div_ceil(TILE)];
    let whole = Clip {
        x0: 0,
        y0: 0,
        x1: width as i64,
        y1: height as i64,
    };
    let mut vertices = Vec::new();
    for p in primitives {
        let Primitive::Mesh(mesh) = &p.primitive else {
            for (at, f) in frosts((width, height), ppp, std::slice::from_ref(p)) {
                let corners = [at.x0, at.y0, at.x1, at.y1].map(|c| c as u64);
                let what = corners.into_iter().fold(f.ramp.to_bits().into(), stir);
                for y in at.y0 as usize / TILE..=(at.y1 - 1) as usize / TILE {
                    let row = y * across;
                    let (from, to) = (at.x0 as usize / TILE, (at.x1 - 1) as usize / TILE);
                    for tile in &mut tiles[row + from..=row + to] {
                        *tile = stir(*tile, what);
                    }
                }
            }
            continue;
        };
        let Some(clip) = whole.within(p.clip_rect * ppp) else {
            continue;
        };
        let texture = match mesh.texture_id {
            TextureId::Managed(id) => id,
            TextureId::User(id) => !id,
        };
        let corners = [clip.x0, clip.y0, clip.x1, clip.y1];
        let place = corners.iter().fold(texture, |h, &c| stir(h, c as u64));
        vertices.clear();
        vertices.extend(mesh.vertices.iter().map(|v| {
            let pair = |a: f32, b: f32| u64::from(a.to_bits()) << 32 | u64::from(b.to_bits());
            let color = u32::from_le_bytes(v.color.to_array());
            stir(
                stir(pair(v.pos.x, v.pos.y), pair(v.uv.x, v.uv.y)),
                color.into(),
            )
        }));
        for t in mesh.indices.as_chunks::<3>().0 {
            let t = t.map(|i| i as usize);
            let [Some(a), Some(b), Some(c)] = t.map(|i| mesh.vertices.get(i)) else {
                continue;
            };
            if [a, b, c].iter().all(|v| v.color == Color32::TRANSPARENT) {
                continue;
            }
            // Every pixel it may touch, and one more around them.
            let span = |a: f32, b: f32, c: f32, from: i64, to: i64| {
                let min = (a.min(b).min(c) * ppp).floor() as i64 - 1;
                let max = (a.max(b).max(c) * ppp).ceil() as i64 + 1;
                (min.max(from), max.min(to))
            };
            let (x0, x1) = span(a.pos.x, b.pos.x, c.pos.x, clip.x0, clip.x1);
            let (y0, y1) = span(a.pos.y, b.pos.y, c.pos.y, clip.y0, clip.y1);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let what = t.iter().fold(place, |h, &i| stir(h, vertices[i]));
            for y in y0 as usize / TILE..=(y1 - 1) as usize / TILE {
                let row = y * across;
                for tile in &mut tiles[row + x0 as usize / TILE..=row + (x1 - 1) as usize / TILE] {
                    *tile = stir(*tile, what);
                }
            }
        }
    }
    tiles
}

/// Where two frames differ: one part for all lines of squares that follow each other.
fn changed(old: &[u64], new: &[u64], (width, height): (usize, usize)) -> Vec<Clip> {
    let across = width.div_ceil(TILE).max(1);
    let mut parts: Vec<Clip> = Vec::new();
    for (row, (old, new)) in old.chunks(across).zip(new.chunks(across)).enumerate() {
        let differs = |i: &usize| old[*i] != new[*i];
        let Some(first) = (0..new.len()).find(differs) else {
            continue;
        };
        let last = (0..new.len()).rfind(differs).unwrap_or(first);
        let part = Clip {
            x0: (first * TILE) as i64,
            y0: (row * TILE) as i64,
            x1: ((last + 1) * TILE).min(width) as i64,
            y1: ((row + 1) * TILE).min(height) as i64,
        };
        match parts.last_mut() {
            Some(above) if above.y1 == part.y0 => {
                above.x0 = above.x0.min(part.x0);
                above.x1 = above.x1.max(part.x1);
                above.y1 = part.y1;
            }
            _ => parts.push(part),
        }
    }
    parts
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
    let centre = [x0 * SUB + SUB / 2, y0 * SUB + SUB / 2];
    let mut next = ends.map(|(a, b)| edge(a, b, centre));
    let down = ends.map(|(a, b)| (b[0] - a[0]) * SUB);
    for y in y0..y1 {
        let at = next;
        for i in 0..3 {
            next[i] += down[i];
        }
        // How far along the row all three edges stay on the inner side.
        let (mut from, mut to) = (0, x1 - x0);
        if to <= NARROW {
            // Most triangles are tiny: looking at each pixel takes less than dividing.
            let inside = |x: i64| (0..3).all(|i| at[i] - bias[i] + step[i] * x >= 0);
            while from < to && !inside(from) {
                from += 1;
            }
            while from < to && !inside(to - 1) {
                to -= 1;
            }
        }
        for i in 0..if x1 - x0 <= NARROW { 0 } else { 3 } {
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
        painter.paint(&mut target, 1.0, &[p], Color32::BLACK, false);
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

    /// A frame of the test: a still card, a disc that moves and one far below that changes
    /// its colour now and then.
    fn scene(ctx: &egui::Context, i: u32) -> (Vec<ClippedPrimitive>, TexturesDelta) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let p = ui.painter();
            let card = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(180.0, 60.0));
            p.rect_filled(card, 12.0, Color32::from_rgb(40, 50, 60));
            let x = 30.0 + 7.3 * i as f32;
            p.circle_filled(
                pos2(x, 45.5),
                12.0,
                Color32::from_rgba_unmultiplied(255, 100, 0, 180),
            );
            let color = if (i / 3).is_multiple_of(2) {
                Color32::RED
            } else {
                Color32::BLUE
            };
            p.circle_filled(pos2(150.0, 170.0), 9.0, color);
            // Below a blur, and something still above it.
            p.add(egui::Shape::Callback(egui::PaintCallback {
                rect: Rect::from_min_max(pos2(0.0, 140.0), pos2(200.0, 200.0)),
                callback: Arc::new(Frost {
                    ramp: 0.3,
                    tint: Color32::BLACK,
                }),
            }));
            p.circle_filled(pos2(40.0, 175.0), 8.0, Color32::WHITE);
        });
        let delta = std::mem::take(&mut out.textures_delta);
        (ctx.tessellate(out.shapes, 1.0), delta)
    }

    #[test]
    fn drawing_only_what_has_changed_gives_the_same_picture() {
        const SIDE: usize = 200;
        let ctx = egui::Context::default();
        let (mut quick, mut slow) = (Painter::default(), Painter::default());
        let mut kept = vec![0u32; SIDE * SIDE];
        for i in 0..20 {
            let (shapes, delta) = scene(&ctx, i);
            quick.update(delta.clone());
            slow.update(delta);
            let mut whole = vec![0u32; SIDE * SIDE];
            for (painter, pixels, keep) in [
                (&mut quick, &mut kept, i > 0),
                (&mut slow, &mut whole, false),
            ] {
                let mut target = Target {
                    pixels,
                    width: SIDE,
                    height: SIDE,
                };
                painter.paint(&mut target, 1.0, &shapes, Color32::BLACK, keep);
            }
            assert!(kept == whole, "frame {i}");
        }
    }

    #[test]
    fn a_still_picture_is_not_drawn_again() {
        const SIZE: (usize, usize) = (200, 200);
        let ctx = egui::Context::default();
        let frames: Vec<_> = [1, 1, 2, 3]
            .map(|i| {
                let (shapes, mut delta) = scene(&ctx, i);
                delta.clear();
                tiles(SIZE, 1.0, &shapes)
            })
            .into();
        assert_eq!(changed(&frames[0], &frames[1], SIZE), []);
        // The disc has moved, the rest is as it was.
        let parts = changed(&frames[1], &frames[2], SIZE);
        assert_eq!(parts.len(), 1);
        assert!(parts[0].y1 <= 64 && parts[0].x1 <= 96, "{parts:?}");
        // The other one has changed as well.
        assert_eq!(changed(&frames[2], &frames[3], SIZE).len(), 2);
    }

    #[test]
    fn a_blur_is_soft_grows_from_above_and_fades_out() {
        const SIDE: usize = 90;
        // Black on the left, white on the right.
        let mut pixels: Vec<u32> = (0..SIDE * SIDE)
            .map(|i| if i % SIDE < SIDE / 2 { 0 } else { 0x00FF_FFFF })
            .collect();
        let mut target = Target {
            pixels: &mut pixels,
            width: SIDE,
            height: SIDE,
        };
        let at = Clip {
            x0: 0,
            y0: 0,
            x1: SIDE as i64,
            y1: SIDE as i64,
        };
        let f = Frost {
            ramp: 0.5,
            tint: Color32::BLACK,
        };
        frost(&mut target, at, 1.0, &f);
        let row = |y: usize| &pixels[y * SIDE..(y + 1) * SIDE];
        assert!(row(0).iter().all(|p| [0, 0x00FF_FFFF].contains(p)));
        let middle: Vec<_> = row(SIDE / 2).iter().map(|p| p & 0xFF).collect();
        assert!(middle.windows(2).all(|w| w[0] <= w[1] && w[1] - w[0] < 20));
        assert!(middle[SIDE / 2 - 6] > 10 && middle[0] < 5, "{middle:?}");
        assert!(row(SIDE - 1).iter().all(|p| *p == 0), "it fades out below");
    }
}
