//! Team Say desktop client.
//!
//! TeamSpeak-like layout in the novo-auto style (`docs/design.md`), on top of the
//! `teamsay-session` engine: QUIC to the server, Opus voice, push-to-talk.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod theme;
mod widgets;

/// `teamsay --connect ADDRESS FINGERPRINT [--nick NICK]` connects on start.
fn startup_args() -> Option<(config::Bookmark, Option<String>)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--connect")?;
    let address = args.get(at + 1)?.clone();
    let fingerprint = args.get(at + 2)?.clone();
    let nick = args
        .iter()
        .position(|a| a == "--nick")
        .and_then(|i| args.get(i + 1).cloned());
    Some((
        config::Bookmark {
            name: address.clone(),
            address,
            fingerprint,
        },
        nick,
    ))
}

fn main() -> eframe::Result {
    let startup = startup_args();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Team Say")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([820.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Team Say",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mut app = app::App::new(cc.egui_ctx.clone());
            if let Some((bookmark, nick)) = startup {
                app.connect_on_start(bookmark, nick);
            }
            Ok(Box::new(app))
        }),
    )
}
