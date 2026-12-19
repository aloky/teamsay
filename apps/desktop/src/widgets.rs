//! Components of the novo-auto look (`docs/design.md` → Components).

use eframe::egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Response, RichText,
    Sense, Stroke, Ui, UiBuilder, Vec2, vec2,
};

use crate::theme::{bold, c, icon, regular, semibold, size};

const FULL: CornerRadius = CornerRadius::same(255);

/// Section card: `section` fill with a header (coloured glyph, title, right-side content).
pub fn section<R>(
    ui: &mut Ui,
    glyph_str: &str,
    icon_color: Color32,
    title: &str,
    right: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(c::SECTION)
        .corner_radius(size::SECTION_RADIUS)
        .inner_margin(Margin::same(size::SECTION_PAD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(size::ROUND_BUTTON);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(glyph_str)
                        .font(icon(glyph_str, 20.0))
                        .color(icon_color),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(title)
                        .font(semibold(17.0))
                        .color(c::TEXT_STRONG),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), right);
            });
            ui.add_space(4.0);
            body(ui)
        })
        .inner
}

/// A clickable rounded card that lightens on hover.
pub fn card(
    ui: &mut Ui,
    fill: Color32,
    hover: Option<Color32>,
    margin: Margin,
    add: impl FnOnce(&mut Ui),
) -> Response {
    let sense = if hover.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui
        .scope_builder(UiBuilder::new().sense(sense), |ui| {
            let fill = match hover {
                Some(h) if ui.response().hovered() => h,
                _ => fill,
            };
            Frame::new()
                .fill(fill)
                .corner_radius(size::ROW_RADIUS)
                .inner_margin(margin)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui);
                });
        })
        .response;
    if hover.is_some() {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Coloured glyph in a tinted circle.
pub fn icon_circle(ui: &mut Ui, glyph: &str, glyph_color: Color32, circle: Color32, d: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), Sense::hover());
    let p = ui.painter();
    p.circle_filled(rect.center(), d / 2.0, circle);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, d * 0.5),
        glyph_color,
    );
}

/// Letter avatar; a green ring while the user speaks.
pub fn avatar(ui: &mut Ui, name: &str, color: Color32, circle: Color32, d: f32, speaking: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d), Sense::hover());
    let p = ui.painter();
    p.circle_filled(rect.center(), d / 2.0, circle);
    let letter: String = name
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_default();
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter,
        semibold(d * 0.45),
        color,
    );
    if speaking {
        p.circle_stroke(rect.center(), d / 2.0 + 1.5, Stroke::new(2.0, c::GREEN));
    }
}

/// Round icon button (`nav` fill, lighter on hover).
pub fn round_button(ui: &mut Ui, glyph: &str, d: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), Sense::click());
    let fill = if resp.hovered() { c::RAISED } else { c::NAV };
    let p = ui.painter();
    p.circle_filled(rect.center(), d / 2.0, fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, d * 0.48),
        c::TEXT_STRONG,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Pill with a glyph and text, as novo-auto's period selector.
pub fn pill(ui: &mut Ui, glyph: &str, glyph_color: Color32, text: &str) -> Response {
    Frame::new()
        .fill(c::PILL)
        .corner_radius(FULL)
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(glyph)
                        .font(icon(glyph, 13.0))
                        .color(glyph_color),
                );
                ui.label(
                    RichText::new(text)
                        .font(regular(13.0))
                        .color(c::TEXT_SECONDARY),
                );
            });
        })
        .response
}

/// Small rounded chip with a coloured border, like novo-auto's "+968".
pub fn chip(ui: &mut Ui, text: &str, color: Color32, border: Color32) {
    Frame::new()
        .stroke(Stroke::new(1.5, border))
        .corner_radius(FULL)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(semibold(13.0)).color(color));
        });
}

/// Thin rounded progress bar.
pub fn progress(ui: &mut Ui, fraction: f32, color: Color32, track: Color32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 4.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, FULL, track);
    let mut fill = rect;
    fill.set_width(w * fraction.clamp(0.0, 1.0));
    p.rect_filled(fill, FULL, color);
}

/// Lavender hero card with a big number and a smaller suffix.
pub fn hero(ui: &mut Ui, caption: &str, big: &str, suffix: &str) {
    Frame::new()
        .fill(c::ACCENT)
        .corner_radius(size::SECTION_RADIUS)
        .inner_margin(Margin::symmetric(22, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(caption)
                    .font(semibold(13.0))
                    .color(c::ON_ACCENT.gamma_multiply(0.7)),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.with_layout(Layout::left_to_right(Align::Max), |ui| {
                    ui.label(RichText::new(big).font(bold(46.0)).color(c::ON_ACCENT));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(suffix)
                            .font(semibold(18.0))
                            .color(c::ON_ACCENT),
                    );
                });
            });
        });
}

/// Stat tile: value on top, coloured glyph and label below.
pub fn tile(ui: &mut Ui, value: &str, glyph: &str, glyph_color: Color32, label: &str) {
    card(ui, c::ROW, None, Margin::symmetric(16, 12), |ui| {
        ui.label(
            RichText::new(value)
                .font(semibold(20.0))
                .color(c::TEXT_STRONG),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(glyph)
                    .font(icon(glyph, 15.0))
                    .color(glyph_color),
            );
            ui.label(
                RichText::new(label)
                    .font(regular(14.0))
                    .color(c::TEXT_SECONDARY),
            );
        });
    });
}

/// Inline text helpers.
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
