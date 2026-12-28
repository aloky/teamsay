//! TeamSay desktop client.
//!
//! A small phone-like window (`docs/design.md`) on top of the `teamsay-session` engine:
//! QUIC to the server, Opus voice, push-to-talk.
//!
//! Own winit loop instead of eframe, so the window can be destroyed while TeamSay sits in
//! the tray and recreated when opened (ADR-0006).
//!
//! ```text
//! teamsay [--connect ADDRESS [FINGERPRINT] [--nick NICK]] [--tray]
//! teamsay teamsay://join/ADDRESS[/FINGERPRINT]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod compared;
mod config;
mod hero;
mod icon;
mod identity;
mod invite;
mod known;
mod lang;
mod motion;
mod overlay;
mod platform;
mod raster;
mod reel;
mod revival;
mod single;
mod theme;
mod tray;
mod update;
mod widgets;
mod window;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{WindowAttributes, WindowId};

use crate::app::WindowRequest;
use crate::tray::{Tray, TrayAction};
use crate::window::Gui;

/// Delay of the working-set trim after the window opens.
const TRIM_AFTER_OPEN: Duration = Duration::from_secs(3);
/// Frame-rate cap (60 fps). egui asks for back-to-back frames while hover and
/// other animations run; without vsync nothing else would limit them (ADR-0006).
const MIN_FRAME: Duration = Duration::from_micros(16_667);

/// How often to look who is talking while the window or the overlay shows it.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How often to look whether the audio devices are still there while connected.
const LISTEN_EVERY: Duration = Duration::from_millis(500);

enum UserEvent {
    /// egui wants a repaint after this delay.
    Repaint(Duration),
    /// Network or connect result arrived.
    Wake,
    /// Another start of TeamSay asked for the window, maybe with an invite link.
    Open(Option<String>),
    Tray(tray_icon::TrayIconEvent),
    Menu(tray_icon::menu::MenuEvent),
}

struct Shell {
    proxy: EventLoopProxy<UserEvent>,
    app: app::App,
    gui: Option<Gui>,
    /// The window is hidden until its first frame is ready.
    shown: bool,
    last_frame: Option<Instant>,
    tray: Option<Tray>,
    /// Exists while it is switched on and there is a connection.
    overlay: Option<overlay::Overlay>,
    repaint_at: Option<Instant>,
    look_at: Option<Instant>,
    listen_at: Option<Instant>,
    /// One working-set trim after the window opens: startup touches memory
    /// (fonts, layout, window styles) that later frames never use.
    trim_at: Option<Instant>,
    open_on_start: bool,
    /// Last window position and size, restored when the window is opened again.
    geometry: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
}

impl Shell {
    fn open_window(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(g) = &self.gui {
            g.window.set_minimized(false);
            g.window.focus_window();
            return;
        }
        self.app.hidden = false;
        self.app.look_for_update();
        let mut attrs = WindowAttributes::default()
            .with_title(self.app.title.clone())
            .with_min_inner_size(LogicalSize::new(300.0, 440.0))
            .with_window_icon(window_icon())
            .with_resizable(true)
            .with_visible(false);
        attrs = without_system_frame(attrs);
        attrs = match self.geometry {
            Some((pos, size)) => attrs.with_position(pos).with_inner_size(size),
            None => attrs.with_inner_size(LogicalSize::new(360.0, 640.0)),
        };
        let gui = match Gui::new(event_loop, attrs) {
            Ok(v) => v,
            Err(e) => {
                // Without a window the client still works from the tray.
                eprintln!("cannot open window: {e:#}");
                return;
            }
        };
        let proxy = Mutex::new(self.proxy.clone());
        gui.ctx.set_request_repaint_callback(move |info| {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(UserEvent::Repaint(info.delay));
            }
        });
        self.gui = Some(gui);
        self.shown = false;
        self.last_frame = None;
        // Windows sends no redraw to a hidden window: paint the first frame now,
        // then show it (see `redraw`). egui lays out on the first pass; a second
        // one gets the final sizes.
        self.paint(event_loop);
        self.paint(event_loop);
        self.trim_at = Instant::now().checked_add(TRIM_AFTER_OPEN);
    }

    /// Destroys the window and the egui state; audio and network keep running.
    fn close_window(&mut self) {
        let Some(g) = self.gui.take() else {
            return;
        };
        let w = &g.window;
        if !w.is_minimized().unwrap_or(false)
            && let Ok(pos) = w.outer_position()
        {
            self.geometry = Some((pos, w.inner_size()));
        }
        drop(g);
        self.repaint_at = None;
        self.trim_at = None;
        self.app.note_hidden();
        platform::release_memory();
    }

    /// Paints a frame now, or schedules it if the last one was less than
    /// [`MIN_FRAME`] ago.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(next) = self.last_frame.and_then(|t| t.checked_add(MIN_FRAME))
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
        self.last_frame = Some(Instant::now());
        let app = &mut self.app;
        app.enlarged = g.window.is_maximized();
        if let Err(e) = g.paint(|ui| app.ui(ui)) {
            eprintln!("{e:#}");
        }
        if !self.shown {
            self.shown = true;
            g.window.set_visible(true);
            g.window.focus_window();
            // What was drawn while it was hidden is lost.
            g.window.request_redraw();
        }
        self.sync(event_loop);
    }

    /// What was asked with the window's own buttons and edges.
    fn window_requests(&mut self, event_loop: &ActiveEventLoop) {
        for r in std::mem::take(&mut self.app.window_requests) {
            let Some(w) = self.window() else {
                return;
            };
            // Failures (not supported by the window system) leave the window as it is.
            match r {
                WindowRequest::Move => drop(w.drag_window()),
                WindowRequest::Resize { x, y } => {
                    use winit::window::ResizeDirection as D;
                    let direction = match (x, y) {
                        (-1, -1) => D::NorthWest,
                        (1, -1) => D::NorthEast,
                        (-1, 1) => D::SouthWest,
                        (1, 1) => D::SouthEast,
                        (-1, _) => D::West,
                        (1, _) => D::East,
                        (_, -1) => D::North,
                        _ => D::South,
                    };
                    drop(w.drag_resize_window(direction));
                }
                WindowRequest::Hide => w.set_minimized(true),
                WindowRequest::Enlarge => w.set_maximized(!w.is_maximized()),
                WindowRequest::Close => self.close_requested(event_loop),
            }
        }
    }

    fn close_requested(&mut self, event_loop: &ActiveEventLoop) {
        let seen = self
            .window()
            .is_some_and(|w| !w.is_minimized().unwrap_or(false));
        if seen && self.tray.is_some() && self.app.ask_about_closing() {
            self.request_redraw();
        } else if self.app.close_to_tray() && self.tray.is_some() {
            self.close_window();
        } else {
            self.app.quit = true;
            self.sync(event_loop);
        }
    }

    /// Applies app state to the window title and the tray; exits on request.
    fn sync(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.quit {
            // A restart opens the window again if it was open.
            self.close_window();
            event_loop.exit();
            return;
        }
        if let Some(g) = &self.gui
            && g.window.title() != self.app.title
        {
            g.window.set_title(&self.app.title);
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

    fn update_overlay(&mut self) {
        if !self.app.wants_overlay() {
            self.overlay = None;
            return;
        }
        if self.overlay.is_none() {
            self.overlay = overlay::Overlay::new();
        }
        if let Some(o) = &mut self.overlay {
            o.update(self.app.overlay_people(), self.app.overlay_corner());
        }
    }

    fn request_redraw(&self) {
        if let Some(g) = &self.gui {
            g.window.request_redraw();
        }
    }

    fn window(&self) -> Option<&winit::window::Window> {
        self.gui.as_ref().map(|g| &*g.window)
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
                self.close_requested(event_loop);
                return;
            }
            WindowEvent::RedrawRequested => {
                self.redraw(event_loop);
                self.window_requests(event_loop);
                return;
            }
            WindowEvent::Resized(_) => {
                let minimized = self
                    .window()
                    .is_some_and(|w| w.is_minimized().unwrap_or(false));
                if minimized && self.app.minimize_to_tray() && self.tray.is_some() {
                    self.close_window();
                    return;
                }
                if minimized {
                    self.app.leave_lobbies();
                }
            }
            _ => {}
        }
        if let Some(g) = &mut self.gui
            && g.on_event(&event)
        {
            g.window.request_redraw();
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
            UserEvent::Open(link) => {
                if let Some(l) = link {
                    self.app.open_invite(&l);
                }
                self.open_window(event_loop);
                self.request_redraw();
            }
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

    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        let now = Instant::now();
        if self.repaint_at.is_some_and(|at| at <= now) {
            self.repaint_at = None;
            self.request_redraw();
        }
        if self.look_at.is_some_and(|at| at <= now) {
            self.look_at = None;
            if self.gui.is_some() && self.app.stale() {
                self.request_redraw();
            }
            self.update_overlay();
        }
        if self.listen_at.is_some_and(|at| at <= now) {
            self.listen_at = None;
            if self.app.watch_audio() {
                self.request_redraw();
                self.sync(event_loop);
            }
        }
        if self.trim_at.is_some_and(|at| at <= now) {
            self.trim_at = None;
            platform::release_memory();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let looking = self.gui.is_some() && self.app.is_online();
        if !looking && !self.app.wants_overlay() {
            self.look_at = None;
            self.overlay = None;
        } else if self.look_at.is_none() {
            self.look_at = Instant::now().checked_add(LOOK_EVERY);
        }
        if !self.app.is_online() {
            self.listen_at = None;
        } else if self.listen_at.is_none() {
            self.listen_at = Instant::now().checked_add(LISTEN_EVERY);
        }
        let next = [self.repaint_at, self.trim_at, self.look_at, self.listen_at]
            .into_iter()
            .flatten()
            .min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// The title bar is ours (`App::frame_bar`); shadow and resizing stay with the system.
#[cfg(windows)]
fn without_system_frame(attrs: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows as _;
    attrs.with_decorations(false).with_undecorated_shadow(true)
}

/// A Mac window without a frame cannot be minimized, so the frame stays, but invisible.
#[cfg(target_os = "macos")]
fn without_system_frame(attrs: WindowAttributes) -> WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS as _;
    attrs
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_titlebar_buttons_hidden(true)
        .with_fullsize_content_view(true)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn without_system_frame(attrs: WindowAttributes) -> WindowAttributes {
    attrs.with_decorations(false)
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
    let mut args: Vec<String> = std::env::args().skip(1).collect();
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
    // A link comes from a web page: nothing that may stand beside it is obeyed.
    let link = args.iter().find(|a| a.starts_with(invite::SCHEME)).cloned();
    if link.is_some() {
        args.clear();
    }
    let updated = args.iter().any(|a| a == update::UPDATED);
    if !app.claim_single_instance(link.as_deref(), updated, move |link| {
        if let Ok(p) = open_proxy.lock() {
            let _ = p.send_event(UserEvent::Open(link));
        }
    }) {
        // The running instance opens its window.
        return Ok(());
    }
    // Not while developing: links should open the installed program.
    #[cfg(all(windows, not(debug_assertions)))]
    platform::register_links();
    #[cfg(target_os = "macos")]
    {
        let proxy = proxy.clone();
        platform::on_link(move |link| {
            eprintln!("opened by a link");
            if link.starts_with(invite::SCHEME) {
                let _ = proxy.send_event(UserEvent::Open(Some(link)));
            }
        });
    }
    update::clean_up();
    if updated {
        app.note_updated();
    }
    if let Some(l) = &link {
        app.open_invite(l);
    }
    if let Some((bookmark, nick)) = startup_connect(&args) {
        app.connect_on_start(bookmark, nick);
    }
    let mut shell = Shell {
        proxy,
        app,
        gui: None,
        shown: false,
        last_frame: None,
        tray: None,
        overlay: None,
        repaint_at: None,
        look_at: None,
        listen_at: None,
        trim_at: None,
        open_on_start: !args.iter().any(|a| a == "--tray"),
        geometry: None,
    };
    event_loop.run_app(&mut shell)?;
    if let Some(args) = shell.app.restart.take() {
        update::restart(&args)?;
    }
    Ok(())
}
