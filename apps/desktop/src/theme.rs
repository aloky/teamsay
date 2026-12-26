//! Visual theme: tokens from `docs/design.md` (orange on black).

use std::sync::Arc;

use egui::{
    self, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle,
    Vec2,
};

/// Colours. Names follow `docs/design.md`; the full palette is kept even where
/// a screen does not use a token yet.
#[allow(dead_code)]
pub mod c {
    use egui::Color32;

    const fn hex(v: u32) -> Color32 {
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    pub const BLACK: Color32 = hex(0x000000);
    pub const YELLOW: Color32 = hex(0xFFCF5C);
    pub const BG: Color32 = hex(0x0E0E0E);
    pub const SECTION: Color32 = hex(0x1A1919);
    pub const NAV: Color32 = hex(0x242323);
    pub const ROW: Color32 = hex(0x242323);
    /// The side of a group of lines.
    pub const GROUP_SIDE: Color32 = hex(0x100F0F);
    pub const PILL: Color32 = hex(0x2B2A2A);
    pub const RAISED: Color32 = hex(0x302F2F);
    pub const CONTROL: Color32 = hex(0x3F3E3E);
    pub const LINE: Color32 = hex(0x363535);

    pub const ACCENT: Color32 = hex(0xFF6A00);
    pub const ON_ACCENT: Color32 = hex(0xFFFFFF);
    /// Less important text on orange.
    pub const ACCENT_FAINT: Color32 = hex(0xFFE0CC);
    pub const ACCENT_TEXT: Color32 = hex(0xFFFFFF);
    pub const ACCENT_DEEP: Color32 = hex(0xC74600);
    pub const ACCENT_LIGHT: Color32 = hex(0xFF8126);
    pub const ACCENT_TINT: Color32 = hex(0x45200A);
    pub const ACCENT_CIRCLE: Color32 = hex(0x4A2204);

    // Raised buttons: face, face under the pointer, side.
    pub const BUTTON: Color32 = hex(0x3F3E3E);
    pub const BUTTON_LIGHT: Color32 = hex(0x4B4A4A);
    pub const BUTTON_SIDE: Color32 = hex(0x272626);
    pub const RED_BUTTON: Color32 = hex(0xD63A3A);
    pub const RED_BUTTON_LIGHT: Color32 = hex(0xE24B4B);
    pub const RED_BUTTON_SIDE: Color32 = hex(0x8A2020);

    pub const GREEN: Color32 = hex(0x10B866);
    pub const GREEN_CIRCLE: Color32 = hex(0x153A28);
    pub const GREEN_CARD: Color32 = hex(0x14291F);
    pub const GREEN_CHIP: Color32 = hex(0x17402B);
    pub const BLUE: Color32 = hex(0x3186FF);
    pub const BLUE_CIRCLE: Color32 = hex(0x0C2458);
    pub const BLUE_CARD: Color32 = hex(0x101D3D);
    pub const BLUE_TRACK: Color32 = hex(0x1B2C55);
    pub const ORANGE: Color32 = hex(0xF8BD14);
    pub const ORANGE_CIRCLE: Color32 = hex(0x453813);
    pub const RED: Color32 = hex(0xFF5A59);
    pub const RED_TINT: Color32 = hex(0x331718);
    pub const RED_CIRCLE: Color32 = hex(0x471D1E);
    pub const VIOLET: Color32 = hex(0xA06BFF);
    pub const GREY: Color32 = hex(0x99A0AD);
    pub const GREY_CIRCLE: Color32 = hex(0x302F2F);

    /// Of roles, in the order of `RoleSettings::color`.
    pub const ROLES: [Color32; teamsay_protocol::moderation::ROLE_COLORS as usize] = [
        GREY,
        ACCENT,
        BLUE,
        GREEN,
        YELLOW,
        RED,
        hex(0xFF6FB5),
        VIOLET,
    ];

    pub const TEXT: Color32 = hex(0xFFFFFF);
    pub const TEXT_STRONG: Color32 = hex(0xFFFFFF);
    pub const TEXT_SECONDARY: Color32 = hex(0xB5B5B5);
    pub const TEXT_SECTION: Color32 = hex(0x99A0AD);
}

/// Spacing and shape, in points.
pub mod size {
    pub const PAGE: i8 = 12;
    /// Between the lowest thing and the edge of the window.
    pub const BOTTOM: i8 = 18;
    /// Cards, buttons and fields are rounded squares; people and the main buttons are
    /// circles.
    pub const CARD_RADIUS: u8 = 18;
    pub const ROW_RADIUS: u8 = 14;
    pub const FIELD_RADIUS: u8 = 12;
    pub const SHEET_RADIUS: u8 = 24;
    pub const ROW_HEIGHT: f32 = 40.0;
    pub const BUTTON_HEIGHT: f32 = 44.0;
}

const REGULAR: &str = "inter";
const SEMIBOLD: &str = "inter-semibold";
const ICONS_FILL: &str = "phosphor-fill";
const ICONS_LINE: &str = "phosphor-bold";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Font for a Phosphor glyph. Icons get their own families with no text font:
/// Inter has glyphs of its own in the Private Use Area that would shadow them.
pub fn icon(glyph: &str, size: f32) -> FontId {
    let family = if crate::icon::LINE.contains(&glyph) {
        ICONS_LINE
    } else {
        ICONS_FILL
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

/// Installs fonts (Inter, Phosphor Fill and Bold) and the dark style.
pub fn install(ctx: &egui::Context) {
    // Only our own fonts: egui's bundled ones (Ubuntu, Hack, emoji) are not used
    // and cost memory (PRD §13).
    let mut fonts = FontDefinitions::empty();
    let font = |bytes: &'static [u8]| Arc::new(FontData::from_static(bytes));
    for (name, bytes) in [
        (
            REGULAR,
            &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..],
        ),
        (
            SEMIBOLD,
            &include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..],
        ),
    ] {
        fonts.font_data.insert(name.into(), font(bytes));
        // Weights fall back to regular Inter for any glyph they lack.
        let chain = if name == REGULAR {
            vec![REGULAR.into()]
        } else {
            vec![name.into(), REGULAR.into()]
        };
        fonts.families.insert(FontFamily::Name(name.into()), chain);
    }
    fonts
        .families
        .insert(FontFamily::Proportional, vec![REGULAR.into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec![REGULAR.into()]);
    for (name, bytes) in [
        (
            ICONS_FILL,
            &include_bytes!("../assets/fonts/Phosphor-Fill.ttf")[..],
        ),
        (
            ICONS_LINE,
            &include_bytes!("../assets/fonts/Phosphor-Bold.ttf")[..],
        ),
    ] {
        fonts.font_data.insert(name.into(), font(bytes));
        fonts
            .families
            .insert(FontFamily::Name(name.into()), vec![name.into()]);
    }
    ctx.set_fonts(fonts);
    // Discs as triangles: scaled pictures of discs would need smooth texture sampling.
    ctx.tessellation_options_mut(|o| o.prerasterized_discs = false);

    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, regular(12.0)),
            (TextStyle::Body, regular(14.0)),
            (TextStyle::Button, semibold(14.0)),
            (TextStyle::Heading, semibold(20.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, 6.0);
        s.button_padding = Vec2::new(14.0, 8.0);
        s.interact_size.y = 32.0;
        s.window_margin = Margin::same(12);
        // Thin bars that appear on hover, like iOS.
        s.scroll = egui::style::ScrollStyle::floating();
        // What scrolls away melts into the background instead of being cut.
        s.scroll.fade.strength = 1.0;
        s.scroll.fade.size = 36.0;

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(c::TEXT);
        v.panel_fill = c::BG;
        v.window_fill = c::SECTION;
        v.window_stroke = Stroke::NONE;
        v.window_corner_radius = CornerRadius::same(size::SHEET_RADIUS);
        v.menu_corner_radius = CornerRadius::same(size::ROW_RADIUS);
        v.extreme_bg_color = c::RAISED;
        v.faint_bg_color = c::ROW;
        v.selection.bg_fill = c::ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(2.0, c::ACCENT);
        v.text_cursor.stroke = Stroke::new(2.0, c::TEXT);
        v.hyperlink_color = c::ACCENT;
        v.warn_fg_color = c::ORANGE;
        v.error_fg_color = c::RED;

        let round = CornerRadius::same(size::FIELD_RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c::SECTION;
        w.noninteractive.weak_bg_fill = c::SECTION;
        w.noninteractive.bg_stroke = Stroke::new(1.0, c::LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, c::TEXT);
        for (state, fill) in [
            (&mut w.inactive, c::RAISED),
            (&mut w.hovered, c::CONTROL),
            (&mut w.active, c::CONTROL),
            (&mut w.open, c::RAISED),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.5, c::TEXT);
            state.corner_radius = round;
            state.expansion = 0.0;
        }
        // Keyboard focus ring (PRD §6 accessibility).
        w.hovered.bg_stroke = Stroke::NONE;
        w.active.bg_stroke = Stroke::new(2.0, c::ACCENT);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_stand_in_the_middle() {
        // A cut font without its side bearings puts every glyph at the left edge.
        let ctx = egui::Context::default();
        install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        for glyph in [
            crate::icon::MICROPHONE,
            crate::icon::CHAT_CIRCLE_TEXT,
            crate::icon::HEADPHONES,
            crate::icon::X,
        ] {
            let galley = ctx.fonts_mut(|f| {
                f.layout_no_wrap(glyph.to_owned(), icon(glyph, 100.0), egui::Color32::WHITE)
            });
            let ink = galley.rows[0].glyphs[0].uv_rect;
            let middle = ink.offset.x + ink.size.x / 2.0;
            assert!((middle - 50.0).abs() < 3.0, "{glyph:?}: {middle}");
        }
    }

    #[test]
    fn the_cut_fonts_have_what_is_drawn() {
        let ctx = egui::Context::default();
        install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let has = |font: FontId, text: &str| ctx.fonts_mut(|f| f.has_glyphs(&font, text));
        for line in include_str!("icon.rs").lines() {
            let Some((_, code)) = line.split_once("\\u{") else {
                continue;
            };
            let code = u32::from_str_radix(code.split('}').next().unwrap(), 16).unwrap();
            let glyph = char::from_u32(code).unwrap().to_string();
            assert!(has(icon(&glyph, 16.0), &glyph), "{line}");
        }
        for text in [
            "Hello — “…” · 100 % <",
            "Привет, ёж «Ы» № 1",
            "Ñandú Łódź Αθήνα",
        ] {
            assert!(
                has(regular(14.0), text) && has(semibold(14.0), text),
                "{text}"
            );
        }
    }
}
