//! Components of the novo-auto look (`docs/design.md` → Components).

use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Layout, Response, RichText, Sense, Stroke,
    Ui, UiBuilder, Vec2, vec2,
};

use crate::theme::{c, icon, regular, semibold};

const FULL: CornerRadius = CornerRadius::same(255);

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
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(d + 4.0), Sense::hover());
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

/// Round toolbar button (`nav` fill, lighter on hover). `alert` = red, for an
/// active mute; `enabled = false` dims it and ignores clicks.
pub fn tool_button(ui: &mut Ui, glyph: &str, d: f32, alert: bool, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), sense);
    let (fill, fg) = match (alert, enabled, resp.hovered()) {
        (true, _, _) => (c::RED_CIRCLE, c::RED),
        (false, false, _) => (c::SECTION, c::TEXT_SECONDARY),
        (false, true, true) => (c::RAISED, c::TEXT_STRONG),
        (false, true, false) => (c::NAV, c::TEXT_STRONG),
    };
    let p = ui.painter();
    p.circle_filled(rect.center(), d / 2.0, fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, d * 0.46),
        fg,
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Pill with a glyph and text, as novo-auto's period selector.
pub fn pill(ui: &mut Ui, glyph: &str, glyph_color: Color32, text: &str) {
    egui::Frame::new()
        .fill(c::PILL)
        .corner_radius(FULL)
        .inner_margin(egui::Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(glyph)
                        .font(icon(glyph, 11.0))
                        .color(glyph_color),
                );
                ui.label(
                    RichText::new(text)
                        .font(regular(13.0))
                        .color(c::TEXT_SECONDARY),
                );
            });
        });
}

/// Pill-shaped tab: `accent` fill when selected, as novo-auto's segmented control.
pub fn tab(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        semibold(13.0),
        if selected { c::ON_ACCENT } else { c::TEXT },
    );
    let size = galley.size() + vec2(28.0, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if selected {
        c::ACCENT
    } else if resp.hovered() {
        c::RAISED
    } else {
        c::PILL
    };
    ui.painter().rect_filled(rect, FULL, fill);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, c::TEXT);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Lavender button with dark text and a glyph, filling the available width.
pub fn primary_button(ui: &mut Ui, glyph: &str, text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
    let fill = if resp.hovered() {
        c::ACCENT_TEXT
    } else {
        c::ACCENT
    };
    let p = ui.painter();
    p.rect_filled(rect, FULL, fill);
    let galley = p.layout_no_wrap(text.to_owned(), semibold(15.0), c::ON_ACCENT);
    let glyph_w = 22.0;
    let left = rect.center().x - (galley.size().x + glyph_w) / 2.0;
    p.text(
        egui::pos2(left + 8.0, rect.center().y),
        Align2::CENTER_CENTER,
        glyph,
        icon(glyph, 16.0),
        c::ON_ACCENT,
    );
    p.galley(
        egui::pos2(left + glyph_w, rect.center().y - galley.size().y / 2.0),
        galley,
        c::ON_ACCENT,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Full-width tree row (server, channel, user): highlighted on hover, `accent_tint`
/// when selected. `indent` shifts the content right.
pub fn tree_row(ui: &mut Ui, indent: f32, selected: bool, add: impl FnOnce(&mut Ui)) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let fill = if selected {
        c::ACCENT_TINT
    } else if resp.hovered() {
        c::RAISED
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 12, fill);
    let mut inner = rect.shrink2(vec2(10.0, 0.0));
    inner.min.x += indent;
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    // Selectable text would take the clicks meant for the row.
    child.style_mut().interaction.selectable_labels = false;
    add(&mut child);
    resp
}

/// Small round indicator before a nickname: green while speaking.
pub fn status_dot(ui: &mut Ui, speaking: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let p = ui.painter();
    if speaking {
        p.circle_filled(rect.center(), 6.0, c::GREEN.gamma_multiply(0.3));
        p.circle_filled(rect.center(), 4.0, c::GREEN);
    } else {
        p.circle_filled(rect.center(), 4.0, c::CONTROL);
    }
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
