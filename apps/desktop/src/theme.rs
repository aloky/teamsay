//! Visual theme: tokens from `docs/design.md` (sampled from novo-auto).

use std::sync::Arc;

use eframe::egui::{
    self, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle,
    Vec2,
};

/// Colours. Names follow `docs/design.md`; the full palette is kept even where
/// a screen does not use a token yet.
#[allow(dead_code)]
pub mod c {
    use eframe::egui::Color32;

    const fn hex(v: u32) -> Color32 {
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    pub const BG: Color32 = hex(0x0D0D0D);
    pub const SECTION: Color32 = hex(0x141414);
    pub const NAV: Color32 = hex(0x1E1E1E);
    pub const ROW: Color32 = hex(0x202020);
    pub const PILL: Color32 = hex(0x232323);
    pub const RAISED: Color32 = hex(0x2A2A2A);
    pub const CONTROL: Color32 = hex(0x363636);
    pub const LINE: Color32 = hex(0x303030);

    pub const ACCENT: Color32 = hex(0x9AA2FA);
    pub const ON_ACCENT: Color32 = hex(0x0B0B0C);
    pub const ACCENT_TEXT: Color32 = hex(0xCFD7FF);
    pub const ACCENT_DEEP: Color32 = hex(0x6471E8);
    pub const ACCENT_TINT: Color32 = hex(0x272834);
    pub const ACCENT_CIRCLE: Color32 = hex(0x2D2F46);

    pub const GREEN: Color32 = hex(0x12C76F);
    pub const GREEN_CIRCLE: Color32 = hex(0x1D3E2E);
    pub const GREEN_CARD: Color32 = hex(0x142D21);
    pub const GREEN_CHIP: Color32 = hex(0x143F2A);
    pub const BLUE: Color32 = hex(0x4DA3FF);
    pub const BLUE_CIRCLE: Color32 = hex(0x1E2D3D);
    pub const BLUE_CARD: Color32 = hex(0x1C2835);
    pub const BLUE_TRACK: Color32 = hex(0x27333F);
    pub const ORANGE: Color32 = hex(0xF5A30A);
    pub const ORANGE_CIRCLE: Color32 = hex(0x46381C);
    pub const RED: Color32 = hex(0xFF6259);
    pub const RED_CIRCLE: Color32 = hex(0x3E2220);
    pub const GREY: Color32 = hex(0x8E8E93);
    pub const GREY_CIRCLE: Color32 = hex(0x2E2E30);

    pub const TEXT: Color32 = hex(0xF2F2F2);
    pub const TEXT_STRONG: Color32 = hex(0xFFFFFF);
    pub const TEXT_SECONDARY: Color32 = hex(0x8E8E8E);
    pub const TEXT_SECTION: Color32 = hex(0x929298);
}

/// Spacing and shape (desktop px).
#[allow(dead_code)]
pub mod size {
    pub const PAGE: f32 = 16.0;
    pub const SECTION_GAP: f32 = 12.0;
    pub const ROW_GAP: f32 = 6.0;
    pub const SECTION_PAD: i8 = 12;
    pub const SECTION_RADIUS: u8 = 22;
    pub const ROW_RADIUS: u8 = 16;
    pub const ROUND_BUTTON: f32 = 36.0;
    pub const ICON_CIRCLE: f32 = 36.0;
    pub const ROW_HEIGHT: f32 = 52.0;
}

const REGULAR: &str = "inter";
const SEMIBOLD: &str = "inter-semibold";
const BOLD: &str = "inter-bold";
const ICONS_FILL: &str = "phosphor-fill";
const ICONS_LINE: &str = "phosphor-bold";

/// Glyphs that are drawn as strokes only: Phosphor's Fill weight puts them on a
/// filled square, so they use the Bold weight instead (SF Symbols does the same).
const LINE_ICONS: [&str; 4] = [
    egui_phosphor::fill::PLUS,
    egui_phosphor::fill::DOTS_THREE,
    egui_phosphor::fill::CARET_DOWN,
    egui_phosphor::fill::WAVEFORM,
];

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Font for a Phosphor glyph. Icons get their own families with no text font:
/// Inter has glyphs of its own in the Private Use Area that would shadow them.
pub fn icon(glyph: &str, size: f32) -> FontId {
    let family = if LINE_ICONS.contains(&glyph) {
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
        (BOLD, &include_bytes!("../assets/fonts/Inter-Bold.ttf")[..]),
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
    for (name, variant) in [
        (ICONS_FILL, egui_phosphor::Variant::Fill),
        (ICONS_LINE, egui_phosphor::Variant::Bold),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(variant.font_data()));
        fonts
            .families
            .insert(FontFamily::Name(name.into()), vec![name.into()]);
    }
    ctx.set_fonts(fonts);

    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, regular(12.0)),
            (TextStyle::Body, regular(14.0)),
            (TextStyle::Button, semibold(14.0)),
            (TextStyle::Heading, bold(28.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, size::ROW_GAP);
        s.button_padding = Vec2::new(14.0, 8.0);
        s.interact_size.y = 32.0;
        s.window_margin = Margin::same(size::SECTION_PAD);
        // Thin bars that appear on hover, like iOS.
        s.scroll = egui::style::ScrollStyle::floating();

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(c::TEXT);
        v.panel_fill = c::BG;
        v.window_fill = c::SECTION;
        v.window_stroke = Stroke::NONE;
        v.window_corner_radius = CornerRadius::same(size::SECTION_RADIUS);
        v.menu_corner_radius = CornerRadius::same(size::ROW_RADIUS);
        v.extreme_bg_color = c::RAISED;
        v.faint_bg_color = c::ROW;
        v.selection.bg_fill = c::ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(2.0, c::ACCENT);
        v.hyperlink_color = c::ACCENT;
        v.warn_fg_color = c::ORANGE;
        v.error_fg_color = c::RED;

        let round = CornerRadius::same(255);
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
