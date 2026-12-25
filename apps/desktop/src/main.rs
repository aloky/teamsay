//! TeamSay desktop client.
//!
//! TeamSpeak-like layout in the novo-auto style (`docs/design.md`), on top of the
//! `teamsay-session` engine: QUIC to the server, Opus voice, push-to-talk.
//!
//! Own winit loop instead of eframe, so the window and its OpenGL context can be
//! destroyed while TeamSay sits in the tray and recreated when opened (ADR-0006).
//!
//! ```text
//! teamsay [--connect ADDRESS [FINGERPRINT] [--nick NICK]] [--tray]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod gl;
mod identity;
mod known;
mod lang;
mod platform;
mod single;
mod theme;
mod tray;
mod widgets;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui_glow::EguiGlow;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::tray::{Tray, TrayAction};

/// Delay of the working-set trim after the window opens.
const TRIM_AFTER_OPEN: Duration = Duration::from_secs(3);
/// Frame-rate cap (60 fps). egui asks for back-to-back frames while hover and
/// other animations run; without vsync nothing else would limit them (ADR-0006).
const MIN_FRAME: Duration = Duration::from_micros(16_667);

enum UserEvent {
    /// egui wants a repaint after this delay.
    Repaint(Duration),
    /// Network or connect result arrived.
    Wake,
    /// Another start of TeamSay asked for the window.
    Open,
    Tray(tray_icon::TrayIconEvent),
    Menu(tray_icon::menu::MenuEvent),
}

/// Everything that exists only while the window is open.
struct Gui {
    egui: EguiGlow,
    gl: Arc<glow::Context>,
    // Dropped after `egui` (field order): the painter's GL objects need the context.
    window: gl::GlWindow,
    shown: bool,
    last_frame: Option<Instant>,
}

struct Shell {
    proxy: EventLoopProxy<UserEvent>,
    app: app::App,
    gui: Option<Gui>,
    tray: Option<Tray>,
    repaint_at: Option<Instant>,
    /// One working-set trim after the window opens: startup touches memory
    /// (driver init, shader compile, font atlas) that later frames never use.
    trim_at: Option<Instant>,
    open_on_start: bool,
    /// Last window position and size, restored when the window is opened again.
    geometry: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
}

impl Shell {
    fn open_window(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(g) = &self.gui {
            g.window.window.set_minimized(false);
            g.window.window.focus_window();
            return;
        }
        let mut attrs = WindowAttributes::default()
            .with_title(self.app.title.clone())
            .with_min_inner_size(LogicalSize::new(820.0, 560.0))
            .with_window_icon(window_icon())
            .with_visible(false);
        attrs = match self.geometry {
            Some((pos, size)) => attrs.with_position(pos).with_inner_size(size),
            None => attrs.with_inner_size(LogicalSize::new(1100.0, 720.0)),
        };
        let (window, gl) = match gl::GlWindow::new(event_loop, attrs) {
            Ok(v) => v,
            Err(e) => {
                // Without a window the client still works from the tray.
                eprintln!("cannot open window: {e:#}");
                return;
            }
        };
        let gl = Arc::new(gl);
        let scale = window.window.scale_factor() as f32;
        let egui = EguiGlow::new(event_loop, Arc::clone(&gl), None, Some(scale), true);
        theme::install(&egui.egui_ctx);
        let proxy = Mutex::new(self.proxy.clone());
        egui.egui_ctx.set_request_repaint_callback(move |info| {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(UserEvent::Repaint(info.delay));
            }
        });
        self.gui = Some(Gui {
            egui,
            gl,
            window,
            shown: false,
            last_frame: None,
        });
        // Windows sends no redraw to a hidden window: paint the first frame now,
        // then show it (see `redraw`). egui lays out on the first pass; a second
        // one gets the final sizes.
        self.paint(event_loop);
        self.paint(event_loop);
        self.trim_at = Instant::now().checked_add(TRIM_AFTER_OPEN);
    }

    /// Destroys the window, its GL context and the egui state; audio and network
    /// keep running.
    fn close_window(&mut self) {
        let Some(mut g) = self.gui.take() else {
            return;
        };
        let w = &g.window.window;
        if !w.is_minimized().unwrap_or(false)
            && let Ok(pos) = w.outer_position()
        {
            self.geometry = Some((pos, w.inner_size()));
        }
        g.egui.destroy();
        drop(g);
        self.repaint_at = None;
        self.trim_at = None;
        self.app.note_hidden();
        platform::release_memory();
    }

    /// Paints a frame now, or schedules it if the last one was less than
    /// [`MIN_FRAME`] ago.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(g) = &self.gui else {
            return;
        };
        if let Some(next) = g.last_frame.and_then(|t| t.checked_add(MIN_FRAME))
            && Instant::now() < next
        {
            self.repaint_at = Some(self.repaint_at.map_or(next, |t| t.min(next)));
            return;
        }
        self.paint(event_loop);
    }

    fn paint(&mut self, event_loop: &ActiveEventLoop) {
        let Some(g) = &mut self.gui else {
            return;
        };
        g.last_frame = Some(Instant::now());
        let app = &mut self.app;
        g.egui.run(&g.window.window, |ui| app.ui(ui));
        let size: [u32; 2] = g.window.window.inner_size().into();
        let bg = theme::c::BG;
        egui_glow::painter::clear(
            &g.gl,
            size,
            [
                f32::from(bg.r()) / 255.0,
                f32::from(bg.g()) / 255.0,
                f32::from(bg.b()) / 255.0,
                1.0,
            ],
        );
        g.egui.paint(&g.window.window);
        if let Err(e) = g.window.swap_buffers() {
            eprintln!("{e:#}");
        }
        if !g.shown {
            g.shown = true;
            g.window.window.set_visible(true);
            g.window.window.focus_window();
        }
        self.sync(event_loop);
    }

    /// Applies app state to the window title and the tray; exits on request.
    fn sync(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.quit {
            self.close_window();
            event_loop.exit();
            return;
        }
        if let Some(g) = &self.gui
            && g.window.window.title() != self.app.title
        {
            g.window.window.set_title(&self.app.title);
        }
        if let Some(t) = &mut self.tray {
            t.update(
                self.app.muted(),
                self.app.deafened(),
                &self.app.status_line(),
            );
        }
    }

    fn tray_action(&mut self, a: TrayAction, event_loop: &ActiveEventLoop) {
        match a {
            TrayAction::Open => self.open_window(event_loop),
            TrayAction::ToggleMute => self.app.toggle_mute(),
            TrayAction::ToggleDeafen => self.app.toggle_deafen(),
            TrayAction::Quit => self.app.quit = true,
        }
        self.request_redraw();
        self.sync(event_loop);
    }

    fn request_redraw(&self) {
        if let Some(g) = &self.gui {
            g.window.window.request_redraw();
        }
    }

    fn window(&self) -> Option<&Window> {
        self.gui.as_ref().map(|g| &g.window.window)
    }
}

impl ApplicationHandler<UserEvent> for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray.is_none() {
            match Tray::new(
                self.app.muted(),
                self.app.deafened(),
                &self.app.status_line(),
            ) {
                Ok(t) => self.tray = Some(t),
                Err(e) => {
                    eprintln!("no tray icon: {e:#}");
                    // Without a tray there is no way back to a closed window.
                    self.open_on_start = true;
                }
            }
        }
        if std::mem::take(&mut self.open_on_start) {
            self.open_window(event_loop);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match &event {
            WindowEvent::CloseRequested => {
                if self.app.close_to_tray() && self.tray.is_some() {
                    self.close_window();
                } else {
                    self.app.quit = true;
                    self.sync(event_loop);
                }
                return;
            }
            WindowEvent::RedrawRequested => {
                self.redraw(event_loop);
                return;
            }
            WindowEvent::Resized(size) => {
                let minimized = self
                    .window()
                    .is_some_and(|w| w.is_minimized().unwrap_or(false));
                if minimized && self.app.minimize_to_tray() && self.tray.is_some() {
                    self.close_window();
                    return;
                }
                if let Some(g) = &self.gui {
                    g.window.resize(*size);
                }
            }
            _ => {}
        }
        if let Some(g) = &mut self.gui {
            let r = g.egui.on_window_event(&g.window.window, &event);
            if r.repaint {
                g.window.window.request_redraw();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Repaint(delay) => {
                if delay.is_zero() {
                    self.request_redraw();
                } else if let Some(at) = Instant::now().checked_add(delay) {
                    self.repaint_at = Some(self.repaint_at.map_or(at, |t| t.min(at)));
                }
            }
            UserEvent::Wake => {
                self.app.poll();
                self.request_redraw();
                self.sync(event_loop);
            }
            UserEvent::Open => self.open_window(event_loop),
            UserEvent::Tray(e) => {
                if let Some(a) = Tray::click_action(&e) {
                    self.tray_action(a, event_loop);
                }
            }
            UserEvent::Menu(e) => {
                if let Some(a) = self.tray.as_ref().and_then(|t| t.menu_action(&e)) {
                    self.tray_action(a, event_loop);
                }
            }
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, _cause: StartCause) {
        let now = Instant::now();
        if self.repaint_at.is_some_and(|at| at <= now) {
            self.repaint_at = None;
            self.request_redraw();
        }
        if self.trim_at.is_some_and(|at| at <= now) {
            self.trim_at = None;
            platform::release_memory();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let next = match (self.repaint_at, self.trim_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        event_loop.set_control_flow(match (self.gui.is_some(), next) {
            (true, Some(at)) => ControlFlow::WaitUntil(at),
            _ => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(mut g) = self.gui.take() {
            g.egui.destroy();
        }
    }
}

fn window_icon() -> Option<winit::window::Icon> {
    let (rgba, size) = tray::icon_rgba(false, 64);
    winit::window::Icon::from_rgba(rgba, size, size).ok()
}

/// `--connect ADDRESS [FINGERPRINT] [--nick NICK]` connects on start. Without a
/// fingerprint the remembered one is used, or the first connection remembers it.
fn startup_connect(args: &[String]) -> Option<(config::Bookmark, Option<String>)> {
    let at = args.iter().position(|a| a == "--connect")?;
    let address = args.get(at + 1)?.clone();
    let fingerprint = args
        .get(at + 2)
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_default();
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

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();

    let wake_proxy = Mutex::new(proxy.clone());
    let wake: teamsay_session::link::Wake = Arc::new(move || {
        if let Ok(p) = wake_proxy.lock() {
            let _ = p.send_event(UserEvent::Wake);
        }
    });
    let tray_proxy = Mutex::new(proxy.clone());
    tray_icon::TrayIconEvent::set_event_handler(Some(move |e| {
        if let Ok(p) = tray_proxy.lock() {
            let _ = p.send_event(UserEvent::Tray(e));
        }
    }));
    let menu_proxy = Mutex::new(proxy.clone());
    tray_icon::menu::MenuEvent::set_event_handler(Some(move |e| {
        if let Ok(p) = menu_proxy.lock() {
            let _ = p.send_event(UserEvent::Menu(e));
        }
    }));

    let mut app = app::App::new(wake);
    let open_proxy = Mutex::new(proxy.clone());
    if !app.claim_single_instance(move || {
        if let Ok(p) = open_proxy.lock() {
            let _ = p.send_event(UserEvent::Open);
        }
    }) {
        // The running instance opens its window.
        return Ok(());
    }
    if let Some((bookmark, nick)) = startup_connect(&args) {
        app.connect_on_start(bookmark, nick);
    }
    let mut shell = Shell {
        proxy,
        app,
        gui: None,
        tray: None,
        repaint_at: None,
        trim_at: None,
        open_on_start: !args.iter().any(|a| a == "--tray"),
        geometry: None,
    };
    event_loop.run_app(&mut shell)?;
    Ok(())
}
