//! Drives the window's interface without a window: frames are laid out by egui, widgets
//! are found by their text and clicked, and the client talks to a real server.

use std::time::Instant;

use egui::{Event as Input, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_session::pipeline::Stats;
use teamsay_transport::ServerIdentity;
use teamsay_transport::auth::ClientKey;

use super::*;

struct Server {
    rt: tokio::runtime::Runtime,
    id: ServerIdentity,
    address: String,
}

impl Server {
    fn start(store: Store) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
        let ep = {
            let _in_runtime = rt.enter();
            teamsay_transport::server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap()
        };
        let address = ep.local_addr().unwrap().to_string();
        let cfg = RelayConfig {
            server_name: "Test".into(),
            ..RelayConfig::default()
        };
        rt.spawn(Relay::new(cfg, store).unwrap().serve(ep));
        Self { rt, id, address }
    }

    fn link(&self, nickname: &str, key: &Arc<ClientKey>) -> anyhow::Result<Link> {
        self.rt.block_on(Link::connect(
            &self.address,
            Trust::Pinned(self.id.fingerprint()),
            nickname,
            Arc::clone(key),
            Arc::new(Stats::default()),
            Arc::new(|| {}),
        ))
    }
}

fn key() -> Arc<ClientKey> {
    Arc::new(ClientKey::ephemeral().unwrap())
}

/// The app with a context to draw it in. No audio devices, no files.
struct Screen {
    app: App,
    ctx: egui::Context,
    time: f64,
    /// Texts of the last frame and where they are, in drawing order.
    texts: Vec<(String, Rect)>,
}

impl Screen {
    fn online(server: &Server, nickname: &str) -> Self {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut app = App::with(Config::default(), KnownServers::default(), Arc::new(|| {}));
        let link = server.link(nickname, &key()).unwrap();
        let w = link.welcome.clone();
        app.conn = Conn::Online(Box::new(Online {
            link,
            audio: None,
            address: server.address.clone(),
            bookmark: Bookmark::default(),
            reconnecting: None,
            me: w.user_id,
            server_name: w.server_name,
            channels: w.channels,
            users: w.users.into_iter().map(|u| (u.id, u)).collect(),
        }));
        let mut s = Self {
            app,
            ctx,
            time: 0.0,
            texts: Vec::new(),
        };
        s.frame(vec![]);
        s
    }

    fn frame(&mut self, events: Vec<Input>) {
        self.time += 0.1;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 720.0))),
            time: Some(self.time),
            events,
            ..RawInput::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        out.textures_delta.clear();
        self.texts.clear();
        for s in out.shapes {
            collect(&s.shape, s.clip_rect, &mut self.texts);
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    /// Draws until `text` appears.
    fn wait(&mut self, text: &str) {
        let start = Instant::now();
        while !self.shows(text) {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "{text:?} is not shown, but {:?}",
                self.texts.iter().map(|(t, _)| t).collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }

    fn press(&mut self, text: &str, button: PointerButton) {
        self.wait(text);
        // Settled: what has just opened may still move.
        self.frame(vec![]);
        self.frame(vec![]);
        // The last one is on top.
        let (_, rect) = self.texts.iter().rfind(|(t, _)| t == text).unwrap();
        let pos = rect.center();
        self.frame(vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Input::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }

    fn click(&mut self, text: &str) {
        self.press(text, PointerButton::Primary);
    }

    /// Types into the field showing `hint`.
    fn fill(&mut self, hint: &str, text: &str) {
        self.click(hint);
        self.frame(vec![Input::Text(text.into())]);
    }
}

fn collect(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
        Shape::Text(t) => {
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            if clip.contains(rect.center()) {
                out.push((t.galley.text().to_owned(), rect));
            }
        }
        _ => {}
    }
}

/// The error that ended a session.
fn closed(link: &Link) -> anyhow::Error {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if let Ok(Event::Closed(e)) = link.events.try_recv() {
            return e;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the session goes on");
}

#[test]
fn an_owner_moderates_from_the_window() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    let guest_key = key();
    let guest = server.link("Guest", &guest_key).unwrap();
    s.wait("Guest");
    assert!(!s.shows("Bans…") && !s.shows("Create channel…"));

    s.click("Me");
    s.click("Become owner…");
    s.fill("32 characters", &token);
    s.click("Confirm");
    s.wait("Your role is now: owner");
    s.wait("Bans…");

    // From the context menu, then from the panel on the right.
    s.press("Guest", PointerButton::Secondary);
    s.click("Mute for everyone");
    s.wait("Guest was muted by a moderator");
    s.click("Guest");
    s.click("Unmute");
    s.wait("Guest can talk again");
    s.click("Make moderator");
    s.wait("Guest: new role, moderator");
    s.click("Make administrator");
    s.wait("Guest: new role, administrator");

    s.click("Kick…");
    s.fill("the user will see it", "noise");
    s.click("Kick");
    let want = Removed {
        banned: false,
        reason: "noise".into(),
    };
    assert_eq!(closed(&guest).downcast_ref(), Some(&want));
    s.wait("Guest was kicked by a moderator");

    let guest = server.link("Guest", &guest_key).unwrap();
    s.click("Guest");
    s.click("Ban…");
    s.click("forever");
    s.click("Ban");
    assert_eq!(connect_error(&closed(&guest)), "you were banned");
    s.wait("Guest was banned");
    let refused = server.link("Guest", &guest_key).err().unwrap();
    assert_eq!(connect_error(&refused), "you are banned on this server");

    s.click("Bans…");
    s.wait("forever · banned by Tester");
    s.click("Unban");
    s.wait("No bans");
    s.click("Close");
    let guest = server.link("Guest", &guest_key).unwrap();

    s.click("Audit log…");
    s.wait("unbanned Guest");
    s.wait("banned Guest forever");
    s.wait("kicked Guest, reason: noise");
    s.wait("role for Guest: administrator");
    s.click("Close");

    s.click("Guest");
    s.click("Transfer the server…");
    s.click("Transfer");
    s.wait("Your role is now: administrator");
    s.wait("Guest: new role, owner");
    // The new owner is out of reach.
    s.frame(vec![]);
    assert!(!s.shows("Kick…") && !s.shows("Mute for everyone"));
    drop(guest);
}

#[test]
fn a_silenced_user_sees_it_and_stops_sending() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let owner = server.link("Owner", &key()).unwrap();
    owner.send(Request::ClaimOwner {
        token: OwnerToken(token),
    });
    let mut s = Screen::online(&server, "Tester");
    let user = s.app.online().unwrap().me;
    let gate = |s: &Screen| s.app.shared.gate.muted.load(Ordering::Relaxed);
    assert!(!gate(&s));

    owner.send(Request::SetServerMute { user, muted: true });
    s.wait("A moderator muted you: nobody hears you");
    assert!(gate(&s));
    // One's own button does not open the microphone.
    s.app.cfg.muted = false;
    s.app.sync_gate();
    assert!(gate(&s));

    owner.send(Request::SetServerMute { user, muted: false });
    s.wait("A moderator unmuted you");
    assert!(!gate(&s));
}

#[test]
fn channels_are_managed_from_the_window() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    s.app.online().unwrap().link.send(Request::ClaimOwner {
        token: OwnerToken(token),
    });

    s.click("Create channel…");
    s.fill("up to 40 characters", "Raid");
    s.click("Create");
    s.wait("Channel “Raid” created");

    s.press("Raid", PointerButton::Secondary);
    s.click("Rename…");
    s.click("Raid");
    let end = |pressed| Input::Key {
        key: Key::End,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    s.frame(vec![end(true), end(false), Input::Text("2".into())]);
    s.click("Save");
    s.wait("Channel “Raid” is now “Raid2”");

    s.press("Raid2", PointerButton::Secondary);
    s.click("Delete…");
    s.click("Delete");
    s.wait("Channel “Raid2” deleted");
    s.frame(vec![]);
    assert!(!s.shows("Raid2"));
}

#[test]
fn the_language_is_chosen_in_the_settings() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.click("Settings");
    s.click("Audio, push-to-talk, language…");
    s.click("Русский");
    s.click("Save");
    s.wait("Настройки");
    assert!(s.shows("Подключения") && !s.shows("Settings"));
}
