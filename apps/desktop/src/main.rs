//! Team Say desktop client.
//!
//! P0: GUI prototype with demo data, styled after novo-auto (`docs/design.md`).
//! It is not connected to the voice pipeline yet.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod theme;
mod widgets;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Team Say")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([960.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Team Say",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::App::demo()))
        }),
    )
}
