//! Drives the window's interface without a window: frames are laid out by egui, widgets
//! are found by their text and clicked, and the client talks to a real server.

use std::time::Instant;

use std::time::Duration;

use egui::{Event as Input, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_session::pipeline::Stats;
use teamsay_transport::ServerIdentity;
use teamsay_transport::auth::ClientKey;

use egui::Key;

use super::*;
use crate::icon;
use crate::invite::Invite;

struct Server {
    rt: tokio::runtime::Runtime,
    id: ServerIdentity,
    address: String,
}

impl Server {
    fn start(store: Store) -> Self {
        Self::start_with(store, teamsay_server::upkeep::Upkeep::default())
    }

    fn start_with(store: Store, upkeep: teamsay_server::upkeep::Upkeep) -> Self {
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
            upkeep,
            ..RelayConfig::default()
        };
        rt.spawn(Relay::new(cfg, store).unwrap().serve(ep));
        Self { rt, id, address }
    }

    fn link(&self, nickname: &str, key: &Arc<ClientKey>) -> anyhow::Result<Link> {
        self.rt.block_on(Link::connect(
            &self.address,
            Trust::Pinned(self.id.fingerprint()),
            Who {
                nickname: nickname.into(),
                key: Arc::clone(key),
                password: Password::default(),
            },
            Arc::new(Stats::default()),
            || None,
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
    /// When the last frame wants the next one.
    next: Duration,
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
            locked: w.locked,
            roles: w.roles,
            channels: w.channels,
            users: w.users.into_iter().map(|u| (u.id, u)).collect(),
            upkeep: Upkeep::default(),
            looks: looks::Looks::default(),
            doubtful: Default::default(),
        }));
        app.ask_faces();
        let mut s = Self {
            app,
            ctx,
            time: 0.0,
            texts: Vec::new(),
            next: Duration::MAX,
        };
        s.frame(vec![]);
        s
    }

    fn frame(&mut self, events: Vec<Input>) {
        self.time += 0.1;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 640.0))),
            time: Some(self.time),
            events,
            ..RawInput::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui));
        out.textures_delta.clear();
        self.next = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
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

    /// Draws until `text` is written among the events in the chat.
    fn hears(&mut self, text: &str) {
        let start = Instant::now();
        while !self.app.log.iter().any(|l| l.text == text) {
            let log = self.app.log.iter().map(|l| &l.text).collect::<Vec<_>>();
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "{text:?} did not happen, but {log:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }

    fn press(&mut self, text: &str, button: PointerButton) {
        self.wait(text);
        // Settled: what has just opened may still move.
        self.settle();
        // Notices cannot be pressed.
        self.app.toasts.clear();
        self.frame(vec![]);
        // The last one is on top.
        let (_, rect) = self.texts.iter().rfind(|(t, _)| t == text).unwrap();
        let pos = rect.center();
        self.press_at(pos, button);
    }

    fn press_at(&mut self, pos: Pos2, button: PointerButton) {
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

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Input::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    /// With its cross; the last one drawn is on top.
    fn close_sheet(&mut self) {
        self.click(icon::X);
        self.settle();
        assert!(self.app.no_sheet());
    }

    /// Sheets have stopped moving.
    fn settle(&mut self) {
        for _ in 0..12 {
            self.frame(vec![]);
        }
    }

    /// Turns the wheel over the middle of the window.
    fn scroll(&mut self, down: f32) {
        self.frame(vec![
            Input::PointerMoved(Pos2::new(180.0, 400.0)),
            Input::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -down),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
        self.settle();
    }

    /// Opens the menu of the window.
    fn menu(&mut self) {
        // The first one, in the header; channels have their own.
        self.wait(icon::DOTS_THREE);
        let first = self.texts.iter().find(|(t, _)| t == icon::DOTS_THREE);
        let pos = first.unwrap().1.center();
        self.press_at(pos, PointerButton::Primary);
    }

    /// The menu of the user and the app.
    fn own(&mut self) {
        self.click(icon::GEAR_SIX);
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
    s.click("Guest");
    s.wait("Member · Lobby");
    assert!(!s.shows("Mute for everyone"));
    s.key(Key::Escape);
    s.settle();
    s.menu();
    s.wait("Become owner");
    assert!(!s.shows("Bans") && !s.shows("Create channel"));
    s.click("Become owner");
    s.fill("32 characters", &token);
    s.click("Confirm");
    s.wait("new role: Owner");

    // Both mouse buttons open the menu.
    s.press("Guest", PointerButton::Secondary);
    s.click("Mute for everyone");
    s.wait("muted by a moderator");
    s.click("Guest");
    s.click("Unmute");
    s.wait("can talk again");
    s.click("Guest");
    s.click("Change role");
    s.click("Moderator");
    s.hears("Guest: new role, Moderator");
    s.click("Guest");
    s.click("Change role");
    s.click("Administrator");
    s.hears("Guest: new role, Administrator");

    s.click("Guest");
    s.click("Kick");
    s.fill("the user will see it", "noise");
    s.click("Kick");
    let want = Removed {
        banned: false,
        reason: "noise".into(),
    };
    assert_eq!(closed(&guest).downcast_ref(), Some(&want));
    s.wait("was kicked by a moderator");

    let guest = server.link("Guest", &guest_key).unwrap();
    s.click("Guest");
    s.click("Ban");
    s.click("forever");
    s.click("Ban");
    assert_eq!(connect_error(&closed(&guest)), "you were banned");
    s.wait("was banned");
    let refused = server.link("Guest", &guest_key).err().unwrap();
    assert_eq!(connect_error(&refused), "you are banned on this server");

    s.menu();
    s.click("Manage the server");
    s.click("Bans");
    s.wait("forever · banned by Tester");
    s.click("Unban");
    s.wait("No bans");
    s.close_sheet();
    let guest = server.link("Guest", &guest_key).unwrap();

    s.menu();
    s.click("Manage the server");
    s.click("Audit log");
    s.wait("unbanned Guest");
    s.wait("banned Guest forever");
    s.wait("kicked Guest, reason: noise");
    s.wait("role for Guest: Administrator");
    s.close_sheet();

    s.click("Guest");
    s.click("Transfer the server");
    s.click("Transfer");
    s.hears("Your role is now: Administrator");
    s.hears("Guest: new role, Owner");
    // The new owner is out of reach.
    s.click("Guest");
    s.wait("Owner · Lobby");
    assert!(!s.shows("Kick") && !s.shows("Mute for everyone"));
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
fn a_server_password_is_set_and_asked_for() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    s.app.online().unwrap().link.send(Request::ClaimOwner {
        token: OwnerToken(token),
    });
    s.wait("new role: Owner");
    s.menu();
    s.click("Manage the server");
    s.click("Server password");
    s.click("Password to connect");
    s.click("password for everyone");
    s.frame(vec![Input::Text("pass".into())]);
    s.click("Save");
    s.wait("The server has a new password");

    // Somebody new types it, first a wrong one.
    s.app.disconnect(false);
    s.app.cfg.nickname = "Guest".into();
    s.app.identity = Some(crate::identity::Identity {
        key: key(),
        problem: None,
    });
    let bookmark = Bookmark {
        address: server.address.clone(),
        fingerprint: server.id.fingerprint().to_string(),
        ..Bookmark::default()
    };
    s.app.start_connect(bookmark, Password::default());
    s.wait("Server password");
    s.settle();
    s.frame(vec![Input::Text("no".into())]);
    s.click("Connect");
    s.wait("wrong password");
    s.settle();
    s.frame(vec![Input::Text("pass".into())]);
    s.click("Connect");
    let start = Instant::now();
    while !s.app.is_online() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
        s.frame(vec![]);
    }
    assert!(s.app.online().unwrap().locked);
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

    s.wait("new role: Owner");
    s.menu();
    s.click("Manage the server");
    s.click("Create channel");
    s.fill("up to 40 characters", "Raid");
    s.click("Create");
    s.wait("New channel");

    // One click joins.
    s.click("Raid");
    s.hears("You joined “Raid”");
    s.press("Raid", PointerButton::Secondary);
    s.click("Channel settings");
    s.click("Raid");
    s.key(Key::End);
    s.frame(vec![Input::Text("2".into())]);
    s.click("Save");
    s.hears("Channel “Raid” is now “Raid2”");

    // With a password, which a member has to type.
    let guest = Screen::online(&server, "Guest");
    let mut guest = guest;
    s.press("Raid2", PointerButton::Secondary);
    s.click("Channel settings");
    s.click("Password to join");
    s.click("password for everyone");
    s.frame(vec![Input::Text("pass".into())]);
    s.click("Save");
    guest.wait(icon::LOCK_SIMPLE);
    guest.click("Raid2");
    guest.wait("Password of the channel");
    guest.settle();
    guest.frame(vec![Input::Text("pass".into())]);
    guest.click("Join");
    guest.hears("You joined “Raid2”");
    drop(guest);
    s.settle();
    s.press("Raid2", PointerButton::Secondary);
    s.click("Channel settings");
    s.click("Password to join");
    s.click("Save");
    let start = Instant::now();
    while s.shows(icon::LOCK_SIMPLE) {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    s.settle();

    // Room for five, then a place to be away: silent, for any number.
    s.press("Raid2", PointerButton::Secondary);
    s.click("Channel settings");
    s.click(icon::TROPHY);
    s.click("No limit");
    s.click("5");
    s.click("Save");
    s.wait("1/5");
    assert!(s.shows(icon::TROPHY));
    assert!(!s.app.shared.gate.muted.load(Ordering::Relaxed));
    s.settle();
    s.press("Raid2", PointerButton::Secondary);
    s.click("Channel settings");
    s.click("AFK channel, no voice");
    s.click("after 30 min");
    s.click("after 15 min");
    s.click("Save");
    let start = Instant::now();
    while !s.app.online().unwrap().afk() {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    assert!(s.app.shared.gate.muted.load(Ordering::Relaxed));
    let settings = &s.app.online().unwrap().channels[1].settings;
    assert_eq!((settings.limit, settings.idle_minutes), (0, 15));
    s.settle();
    s.press("Raid2", PointerButton::Secondary);
    s.click("Move up");
    let start = Instant::now();
    while s.app.online().unwrap().channels[0].settings.name != "Raid2" {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    s.key(Key::Escape);
    s.settle();

    s.press("Raid2", PointerButton::Secondary);
    s.click("Delete");
    s.click("Delete");
    s.wait("Channel deleted");
    s.frame(vec![]);
    s.app.toasts.clear();
    s.frame(vec![]);
    assert!(!s.shows("Raid2"));
}

#[test]
fn roles_are_made_and_decide_who_enters() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    s.app.online().unwrap().link.send(Request::ClaimOwner {
        token: OwnerToken(token),
    });
    s.wait("new role: Owner");
    s.app.online().unwrap().link.send(Request::CreateChannel {
        settings: ChannelSettings::named("Raid"),
        password: Password::default(),
    });
    s.wait("New channel");

    // A new role is the lowest one, then it goes up.
    s.menu();
    s.click("Manage the server");
    s.click("Roles");
    s.wait("for newcomers");
    s.click("Create role");
    s.fill("up to 24 characters", "Raider");
    s.click("Member: talks and writes");
    s.click("I choose myself");
    s.click("Write in the chat");
    s.click("Create");
    s.click("Raider");
    s.click("Move up");
    let start = Instant::now();
    while s.app.online().unwrap().roles.list[2].settings.name != "Raider" {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    s.close_sheet();

    s.press("Raid", PointerButton::Secondary);
    s.click("Channel settings");
    s.settle();
    s.scroll(400.0);
    s.click("Only for some roles");
    s.click("Raider");
    s.click("Save");

    // A guest is kept out until they get the role.
    let mut guest = Screen::online(&server, "Guest");
    guest.wait("Not for your role");
    guest.click("Raid");
    guest.wait("Could not join the channel: you do not have the right to do this");
    s.click("Guest");
    s.click("Change role");
    s.click("Raider");
    guest.hears("Your role is now: Raider");
    guest.click("Raid");
    guest.hears("You joined “Raid”");
    guest.click(icon::CHAT_CIRCLE_TEXT);
    guest.wait("Your role only reads");

    // Without the role the default one is left, and the room is closed again.
    s.settle();
    s.menu();
    s.click("Manage the server");
    s.click("Roles");
    s.click("Raider");
    s.click("Delete");
    s.click("Delete");
    guest.wait("Message to everyone");
    guest.click(icon::CARET_LEFT);
    guest.wait("Not for your role");
}

#[test]
fn the_language_is_chosen_in_the_settings() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.own();
    s.click("App settings");
    s.settle();
    s.click("English");
    s.click("Русский");
    // At once, also here.
    s.wait("Искать обновления");
    s.close_sheet();
    s.own();
    s.wait("Настройки приложения");
    s.settle();
    assert!(s.shows("Закрыть TeamSay") && !s.shows("App settings"));
}

#[test]
fn a_new_nickname_is_shown_at_once() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.app.cfg.nickname = "Tester".into();
    let _guest = server.link("Guest", &key()).unwrap();
    s.wait("Guest");
    let change = |s: &mut Screen, to: &str| {
        s.own();
        s.click("Nickname and avatar");
        s.app.settings.as_mut().unwrap().draft.nickname = to.into();
        s.wait("Save the nickname");
        s.settle();
        s.click("Save the nickname");
    };
    change(&mut s, "guest");
    s.wait("Somebody here is called guest already");
    assert_eq!(s.app.cfg.nickname, "Tester");
    // The server takes one in a second.
    std::thread::sleep(Duration::from_millis(1100));
    change(&mut s, "Anna");
    s.wait("before: Tester");
    s.settle();
    assert!(s.shows("Anna") && !s.shows("Tester"));
    assert_eq!(s.app.cfg.nickname, "Anna");
}

#[test]
fn a_random_avatar_is_chosen_and_seen_by_the_others() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.app.cfg.nickname = "Tester".into();
    let mut other = Screen::online(&server, "Guest");
    s.wait("Guest");
    let me = s.app.online().unwrap().me;
    let seen = |s: &Screen| s.app.online().unwrap().face(me);
    assert_eq!((seen(&s), seen(&other)), (me, me));

    s.own();
    s.click("Nickname and avatar");
    s.click("Random avatar");
    // Nobody has it before the row stands still.
    assert_eq!(seen(&s), me);
    for _ in 0..20 {
        s.frame(vec![]);
    }
    let first = seen(&s);
    s.click("Random avatar");
    for _ in 0..20 {
        s.frame(vec![]);
    }
    let second = seen(&s);
    assert!(first != me && second != first);
    assert_eq!(s.app.cfg.face, Some(second));
    let until = Instant::now() + Duration::from_secs(10);
    while seen(&other) != second {
        assert!(Instant::now() < until, "the other one does not see it");
        s.frame(Vec::new());
        other.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_avatar_beside_is_clicked_swiped_or_turned_to() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.own();
    s.click("Nickname and avatar");
    s.settle();
    let reel = |s: &Screen| {
        s.app
            .settings
            .as_ref()
            .unwrap()
            .reel
            .as_ref()
            .unwrap()
            .face()
    };
    let own = reel(&s);
    let chosen = |s: &Screen| Some(reel(s)).filter(|f| *f != own);
    // The row is above the button.
    let (_, button) = s.texts.iter().find(|(t, _)| t == "Random avatar").unwrap();
    let middle = button.center() - vec2(0.0, 80.0);
    assert_eq!(chosen(&s), None);
    s.press_at(middle, PointerButton::Primary);
    assert_eq!(chosen(&s), None);
    s.press_at(middle + vec2(84.0, 0.0), PointerButton::Primary);
    let next = chosen(&s);
    assert!(next.is_some());

    // Back with the keys and to the same one again with the mouse.
    for _ in 0..30 {
        s.frame(vec![]);
    }
    s.key(Key::ArrowLeft);
    assert_eq!(chosen(&s), None);
    for _ in 0..30 {
        s.frame(vec![]);
    }
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    s.frame(vec![button(middle, true)]);
    for i in 1..=10 {
        let to = middle - vec2(6.2 * i as f32, 0.0);
        s.frame(vec![Input::PointerMoved(to)]);
    }
    s.settle();
    s.frame(vec![button(middle - vec2(62.0, 0.0), false)]);
    assert_eq!(chosen(&s), next);
}

#[test]
fn leaving_the_server_closing_and_quitting_are_three_things() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    // The window is closed for the first time.
    assert!(s.app.ask_about_closing());
    s.click("Keep running");
    assert_eq!(
        std::mem::take(&mut s.app.window_requests),
        [WindowRequest::Close]
    );
    assert!(s.app.close_to_tray() && !s.app.ask_about_closing());
    assert!(!s.app.quit && s.app.online().is_some());

    s.app
        .push(Tab::Server, Kind::Chat, None, "only for this server".into());
    s.menu();
    s.click("Disconnect from the server");
    assert!(!s.app.quit && s.app.online().is_none());
    // What was said there does not go along to another one.
    assert!(!s.app.log.is_empty());
    s.app.actions.push(Action::Connect(Bookmark {
        address: "127.0.0.1:1".into(),
        ..Bookmark::default()
    }));
    s.app.cfg.nickname = "Tester".into();
    s.frame(vec![]);
    assert!(s.app.log.iter().all(|l| l.kind != Kind::Chat));
    s.app.disconnect(false);

    s.own();
    s.click("Quit TeamSay");
    assert!(s.app.quit);
}

#[test]
fn who_hears_nobody_is_not_heard() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    // Sound off, microphone off for others too.
    let now = |s: &Screen| {
        let gate = s.app.shared.gate.muted.load(Ordering::Relaxed);
        (gate, s.app.muted(), s.app.deafened())
    };
    s.click(icon::HEADPHONES);
    assert_eq!(now(&s), (true, true, true));
    let start = Instant::now();
    while !s
        .app
        .online()
        .unwrap()
        .users
        .values()
        .all(|u| u.muted && u.deafened)
    {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    // Back to what it was: on, or off if it had been off.
    s.app.toggle_deafen();
    assert_eq!(now(&s), (false, false, false));
    s.app.toggle_mute();
    s.app.toggle_deafen();
    s.app.toggle_deafen();
    assert_eq!(now(&s), (true, true, false));
    // Turning on the microphone turns on the sound.
    s.app.toggle_deafen();
    s.app.toggle_mute();
    assert_eq!(now(&s), (false, false, false));
}

#[test]
fn rooms_open_and_close_and_come_to_rest() {
    let mut store = Store::open_in_memory().unwrap();
    let rooms = ["Lobby".into(), "Raid".into(), "Break".into()];
    store.channels_or_init(&rooms).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    s.settle();
    let place = |s: &Screen| s.texts.iter().find(|(t, _)| t == "Raid").unwrap().1.top();
    let shut = place(&s);
    // Without the server, which would answer some frames later.
    let Conn::Online(o) = &mut s.app.conn else {
        unreachable!()
    };
    let raid = o.channels[1].id;
    o.users.get_mut(&o.me).unwrap().channel = raid;
    s.frame(vec![]);
    let now = place(&s);
    assert!(now < shut && now > shut - 50.0, "{shut} -> {now}");
    assert!(s.next.is_zero());
    s.settle();
    assert!(place(&s) < shut - 40.0, "the room above has closed");
    // Nothing is drawn while nothing moves; notices fade later.
    std::thread::sleep(Duration::from_millis(200));
    s.frame(vec![]);
    assert!(s.next > Duration::from_secs(1), "{:?}", s.next);
    // A room is entered with a press as before.
    s.click("Break");
    s.hears("You joined “Break”");
}

#[test]
fn notices_say_who_did_what_and_take_turns() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let guest = server.link("Guest", &key()).unwrap();
    s.wait("online · Lobby");
    // Where somebody is now replaces where they were.
    drop(guest);
    s.wait("disconnected");
    assert!(!s.shows("online · Lobby") && s.app.toasts.len() == 1);
    for i in 0..4 {
        s.app.info(format!("notice {i}"));
    }
    s.app.error("trouble".into());
    std::thread::sleep(Duration::from_millis(300));
    s.frame(vec![]);
    for (text, there) in [("notice 1", false), ("notice 2", true), ("trouble", true)] {
        assert_eq!(s.shows(text), there, "{text}");
    }
    // The window sleeps while they only stand there.
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..20 {
        s.frame(vec![]);
    }
    assert!(s.next > Duration::from_millis(500), "{:?}", s.next);
}

#[test]
fn messages_wait_behind_the_chat_button() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let guest = server.link("Guest", &key()).unwrap();
    s.wait("Guest");
    guest.say(ChatTarget::Channel, "hello".into());
    let start = Instant::now();
    while s.app.unread != [false, true] {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    // Until then the notice says it.
    s.wait("hello");
    s.app.toasts.clear();
    s.frame(vec![]);
    assert!(!s.shows("hello"));
    // Opens where the news is.
    s.click(icon::CHAT_CIRCLE_TEXT);
    s.wait("hello");
    assert_eq!(s.app.unread, [false, false]);
    s.fill("Message to the channel", "hi there");
    s.key(Key::Enter);
    s.wait("hi there");
    s.click(icon::CARET_LEFT);
    s.wait("Lobby");
    assert!(!s.shows("hi there"));
    // A long chat opens at its end.
    for i in 0..60 {
        let from = Sender {
            id: 9,
            name: "Guest".into(),
            me: false,
        };
        s.app
            .push(Tab::Channel, Kind::Chat, Some(from), format!("line {i}"));
    }
    s.click(icon::CHAT_CIRCLE_TEXT);
    s.wait("line 59");
    assert!(!s.shows("line 0"));
    // Everything that happened in a row is folded.
    for i in 0..6 {
        s.app
            .push(Tab::Server, Kind::Info, None, format!("event {i}"));
    }
    s.click("Everyone");
    s.wait("event 5");
    assert!(!s.shows("event 0"));
}

#[test]
fn a_server_is_added_kept_and_removed() {
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let app = App::with(Config::default(), KnownServers::default(), Arc::new(|| {}));
    let mut s = Screen {
        app,
        ctx,
        time: 0.0,
        texts: Vec::new(),
        next: Duration::MAX,
    };
    s.frame(vec![]);
    s.click("Connect");
    s.wait("Nickname: 1 to 32 characters, no control characters");
    s.fill("how others see you", "Tester");
    s.click("Connect");
    s.wait("Enter an invite link or the server address");
    s.fill("example.org", "voice.test:1");
    s.app.cfg.bookmarks.push(Bookmark {
        name: "Friends".into(),
        address: "voice.test:1".into(),
        fingerprint: String::new(),
    });
    s.wait("Friends");
    s.click("New server");
    s.wait("Invite link or server address");
    s.click(icon::CARET_LEFT);
    s.press("Friends", PointerButton::Secondary);
    s.click("Remove");
    s.wait("Invite link or server address");
    assert!(s.app.cfg.bookmarks.is_empty());
}

#[test]
fn the_title_bar_controls_the_window() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    for (glyph, want) in [
        (icon::MINUS, WindowRequest::Hide),
        (icon::SQUARE, WindowRequest::Enlarge),
        (icon::X, WindowRequest::Close),
    ] {
        s.click(glyph);
        assert_eq!(std::mem::take(&mut s.app.window_requests), [want]);
    }
    let press = |s: &mut Screen, from: Pos2, to: Pos2| {
        let button = |pos, pressed| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        s.frame(vec![Input::PointerMoved(from)]);
        s.frame(vec![button(from, true)]);
        s.frame(vec![Input::PointerMoved(to)]);
        s.frame(vec![Input::PointerMoved(to)]);
        s.frame(vec![button(to, false)]);
        std::mem::take(&mut s.app.window_requests)
    };
    let bar = Pos2::new(150.0, 18.0);
    assert_eq!(
        press(&mut s, bar, Pos2::new(180.0, 60.0)),
        [WindowRequest::Move]
    );
    let corner = Pos2::new(358.0, 638.0);
    let asked = press(&mut s, corner, Pos2::new(300.0, 600.0));
    // On macOS the system itself resizes the window at its edges.
    if cfg!(target_os = "macos") {
        assert_eq!(asked, []);
    } else {
        assert_eq!(asked, [WindowRequest::Resize { x: 1, y: 1 }]);
    }
}

#[test]
fn a_sheet_is_swiped_away() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let swipe = |s: &mut Screen, by: f32| {
        s.menu();
        s.wait("Disconnect from the server");
        s.settle();
        let (_, rect) = s
            .texts
            .iter()
            .rfind(|(t, _)| t == "Disconnect from the server")
            .unwrap();
        let from = rect.center();
        let button = |pos, pressed| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        s.frame(vec![Input::PointerMoved(from)]);
        s.frame(vec![button(from, true)]);
        for i in 1..=10 {
            let pos = from + vec2(0.0, by * i as f32 / 10.0);
            s.frame(vec![Input::PointerMoved(pos)]);
        }
        let end = from + vec2(0.0, by);
        s.settle();
        s.frame(vec![button(end, false)]);
        s.settle();
    };
    // A short pull springs back, and is not a click on the line under the finger.
    swipe(&mut s, 20.0);
    assert!(s.app.sheet == Some(Sheet::Main) && s.app.online().is_some());
    s.close_sheet();
    swipe(&mut s, 160.0);
    assert!(s.app.no_sheet());
}

impl Screen {
    /// Without a server.
    fn offline() -> Self {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let app = App::with(Config::default(), KnownServers::default(), Arc::new(|| {}));
        let mut s = Self {
            app,
            ctx,
            time: 0.0,
            texts: Vec::new(),
            next: Duration::MAX,
        };
        s.frame(vec![]);
        s
    }
}

#[test]
fn an_invite_link_asks_and_then_connects_to_the_right_server() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let invite = |fingerprint| Invite {
        address: server.address.clone(),
        fingerprint: Some(fingerprint),
    };
    let mut s = Screen::offline();
    s.app.open_invite("teamsay://join/nothing here");
    s.wait("This invite link is damaged");

    let link = invite(server.id.fingerprint()).link();
    s.app
        .open_invite(&link.replace("https://teamsay.novo.kg/join#", "teamsay://join/"));
    s.wait("Join this server?");
    s.click("Join");
    s.wait("Nickname: 1 to 32 characters, no control characters");
    s.settle();
    assert!(!s.app.is_online());
    // The form behind the sheet has the same hint; the sheet is on top.
    s.fill("how others see you", "Tester");
    s.click("Join");
    s.wait("Lobby");
    // Alone here: the way to change that is on the screen.
    s.click("Invite friends");
    s.wait("Invite link copied. It works only inside your network");

    // Someone else's certificate in the link stops a first connection.
    let mut s = Screen::offline();
    s.app.cfg.nickname = "Tester".into();
    s.app
        .open_invite(&invite("ab".repeat(32).parse().unwrap()).link());
    s.click("Join");
    s.wait("The server's certificate has changed");
}

#[test]
fn an_invite_link_fits_into_the_address_field() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let link = Invite {
        address: server.address.clone(),
        fingerprint: Some(server.id.fingerprint()),
    }
    .link();
    let mut s = Screen::offline();
    s.fill("how others see you", "Tester");
    s.fill("example.org", &link);
    s.click("Connect");
    s.wait("Lobby");
    assert_eq!(s.app.cfg.bookmarks[0].address, server.address);
}

#[test]
fn the_volume_of_one_person_is_kept() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let _guest = server.link("Guest", &key()).unwrap();
    s.click("Guest");
    s.wait("Volume for you: 100 %");
    s.settle();
    let label = s
        .texts
        .iter()
        .find(|(t, _)| t.starts_with("Volume for you"));
    let below = label.unwrap().1.left_bottom() + vec2(80.0, 24.0);
    s.press_at(below, PointerButton::Primary);
    let kept = s.app.cfg.volumes.clone();
    assert!(kept.len() == 1 && kept[0].percent < 100, "{kept:?}");
    // The sheet stays open while the slider is moved.
    s.wait(&format!("Volume for you: {} %", kept[0].percent));
    s.app.set_volume(kept[0].user, 100, true);
    assert!(s.app.cfg.volumes.is_empty());
}

#[test]
fn a_key_from_another_computer_replaces_this_one() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    s.own();
    s.click("My key");
    s.click("Copy my key");
    // Only after it has said what the key is worth.
    s.wait("Copy the key?");
    s.click("Copy");
    s.wait("Key copied. In a minute it is gone from the clipboard");
    s.settle();
    let mine = s.app.identity.as_ref().unwrap().key.public_key();
    s.own();
    s.click("My key");
    s.click("Use a key from another computer");
    s.fill("teamsay-key-…", "teamsay-key-123");
    s.click("Replace");
    s.wait("This is not a complete key. Copy it again on the other computer.");
    let other = key();
    s.app
        .key_dialog
        .as_mut()
        .unwrap()
        .set(&other.to_code().unwrap());
    s.click("Replace");
    s.settle();
    let now = s.app.identity.as_ref().unwrap().key.public_key();
    assert!(now == other.public_key() && now != mine);
}

#[test]
fn the_way_the_microphone_opens_is_chosen_in_the_settings() {
    let mut s = Screen::offline();
    s.own();
    s.click("Microphone and sound");
    s.click("Push-to-talk");
    s.click("When I talk");
    s.scroll(200.0);
    s.wait("Louder than the mark: others hear you");
    assert!(s.app.audio_settings().denoise);
    s.click("Noise suppression");
    s.click("Echo cancellation");
    s.click("Sounds when people come and go");
    let c = &s.app.cfg;
    assert!(c.ptt.is_empty() && c.voice);
    assert_eq!(s.app.audio_settings().voice, Some(-40.0));
    let audio = s.app.audio_settings();
    assert!(!audio.denoise && !audio.echo && !c.sounds && c.even);
}

#[test]
fn the_owner_updates_the_server_from_the_menu() {
    let dir = std::env::temp_dir().join(format!("teamsay-button-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let upkeep = teamsay_server::upkeep::Upkeep {
        request: dir.join("request"),
        status: dir.join("status"),
    };
    std::fs::write(&upkeep.status, "ok\n").unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start_with(store, upkeep.clone());
    let mut s = Screen::online(&server, "Boss");
    let new = crate::update::Version::parse("99.0.0").unwrap();
    s.app.update = Update::Found(new);
    s.menu();
    s.wait("Become owner");
    assert!(!s.shows("Update the server to 99.0.0"));
    s.click("Become owner");
    s.fill("32 characters", &token);
    s.click("Confirm");
    s.wait("new role: Owner");
    s.menu();
    s.click("Update the server to 99.0.0");
    s.wait("Update the server");
    assert!(!upkeep.request.exists());
    s.click("Update");
    s.settle();
    s.menu();
    s.wait("Updating the server…");
    // The server writes it a moment after it was asked.
    let start = Instant::now();
    while !upkeep.request.exists() {
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
    }
    // What the service of the system does.
    std::fs::write(&upkeep.status, "failed\nno network\n").unwrap();
    std::fs::remove_file(&upkeep.request).unwrap();
    s.wait("The server was not updated: no network");
    s.wait("Update the server to 99.0.0");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_version_is_offered() {
    let mut s = Screen::offline();
    let v = crate::update::Version::current();
    s.app.news.0.send(News::Found(v)).unwrap();
    s.wait(&format!("Update to {v}"));
    s.app.update = Update::Loading(v);
    s.app
        .news
        .0
        .send(News::Failed("no network".into()))
        .unwrap();
    s.wait(&format!("Update to {v}"));
    // Installed: the program starts again.
    s.app.news.0.send(News::Installed).unwrap();
    s.frame(vec![]);
    assert!(s.app.quit && s.app.restart == Some(vec![]));
}

impl Screen {
    /// Writes what is on the screen to `name`.ppm in the folder `TEAMSAY_PICTURES`.
    fn picture(&mut self, name: &str) {
        self.scrolled(name, 0.0);
    }

    /// After turning the wheel `down` points.
    fn scrolled(&mut self, name: &str, down: f32) {
        use crate::raster::{Painter, Target, pack};
        const SCALE: f32 = 2.0;
        let (w, h) = (720, 1280);
        self.app.toasts.clear();
        self.settle();
        // A context of its own has all the glyphs in its first picture.
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.set_pixels_per_point(SCALE);
        let mut painter = Painter::default();
        let mut pixels = vec![pack(crate::theme::c::BG); w * h];
        for i in 0..30 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 640.0))),
                time: Some(f64::from(i) * 0.1),
                events: if i == 10 && down > 0.0 {
                    vec![
                        Input::PointerMoved(Pos2::new(180.0, 400.0)),
                        Input::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: vec2(0.0, -down),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            modifiers: Modifiers::NONE,
                        },
                    ]
                } else {
                    vec![]
                },
                ..RawInput::default()
            };
            let app = &mut self.app;
            let out = ctx.run_ui(input, |ui| app.ui(ui));
            let shapes = ctx.tessellate(out.shapes, SCALE);
            painter.update(out.textures_delta);
            if i == 29 {
                let mut target = Target {
                    pixels: &mut pixels,
                    width: w,
                    height: h,
                };
                painter.paint(&mut target, SCALE, &shapes, crate::theme::c::BG, false);
            }
        }
        let folder = std::env::var("TEAMSAY_PICTURES").expect("TEAMSAY_PICTURES is a folder");
        let mut file = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in pixels {
            file.extend_from_slice(&p.to_be_bytes()[1..]);
        }
        std::fs::write(
            std::path::Path::new(&folder).join(format!("{name}.ppm")),
            file,
        )
        .unwrap();
    }
}

/// Not a test: pictures of the sheets, to look at after a change of the design.
#[test]
#[ignore = "writes pictures to the folder TEAMSAY_PICTURES"]
fn pictures_of_the_sheets() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Tester");
    let _guest = server.link("Guest", &key()).unwrap();
    s.wait("Guest");
    if let Some(o) = s.app.online() {
        o.link.send(Request::ClaimOwner {
            token: OwnerToken(token),
        });
    }
    s.wait("new role: Owner");
    s.app.cfg.nickname = "Tester".into();
    let (me, guest) = {
        let o = s.app.online().unwrap();
        let guest = o.users.values().find(|u| u.id != o.me).unwrap().id;
        (o.me, guest)
    };
    let sheets = [
        ("01-server", Sheet::Main),
        ("02-manage", Sheet::Manage),
        ("03-own", Sheet::Own),
        ("04-user", Sheet::User(guest)),
        ("05-me", Sheet::User(me)),
        ("06-channel", Sheet::Channel(1)),
        ("07-roles", Sheet::Roles),
        ("08-role", Sheet::Role(RoleId(2))),
        ("09-give-role", Sheet::GiveRole(guest)),
        ("10-key", Sheet::Key),
    ];
    for (name, sheet) in sheets {
        s.app.sheet = Some(sheet);
        s.picture(name);
    }
    s.app.sheet = None;
    for (name, page) in [
        ("11-profile", SettingsPage::Profile),
        ("12-voice", SettingsPage::Voice),
        ("13-app", SettingsPage::App),
    ] {
        s.app.actions.push(Action::OpenSettings(page));
        s.picture(name);
        s.app.settings = None;
    }
    let (user, name) = (guest, "Guest".to_owned());
    let reason = String::new();
    let dialogs = [
        (
            "14-new-channel",
            AdminDialog::Channel {
                id: None,
                settings: ChannelSettings::default(),
                lock: Lock::default(),
            },
        ),
        (
            "15-ban",
            AdminDialog::Ban {
                user,
                name: name.clone(),
                reason: reason.clone(),
                minutes: 0,
            },
        ),
        ("16-kick", AdminDialog::Kick { user, name, reason }),
        (
            "17-delete",
            AdminDialog::Delete {
                channel: 1,
                name: "Lobby".into(),
            },
        ),
        ("18-password", AdminDialog::ServerPassword(Lock::new(false))),
    ];
    for (name, dialog) in dialogs {
        s.app.admin_dialog = Some(dialog);
        s.picture(name);
        s.app.admin_dialog = None;
    }
    s.app.actions.push(Action::OpenAudit);
    s.frame(vec![]);
    s.wait("just now");
    s.picture("19-audit");
    s.app.list_window = None;
    s.app.copying_key = true;
    s.picture("20-copy-key");
}

/// Not a test: pictures of the start screen, the first time and later.
#[test]
#[ignore = "writes pictures to the folder TEAMSAY_PICTURES"]
fn pictures_of_the_start() {
    let mut s = Screen::offline();
    s.picture("21-first");
    s.app.cfg.nickname = "Tester".into();
    s.app.cfg.face = Some(17);
    for (name, address) in [("Friends", "voice.test:1"), ("Work", "work.test:1")] {
        s.app.cfg.bookmarks.push(Bookmark {
            name: name.into(),
            address: address.into(),
            fingerprint: String::new(),
        });
    }
    s.picture("22-start");
}

/// Not a test: how long a frame of the start screen takes, in microseconds. Run it with
/// `--release`.
#[test]
#[ignore = "measures"]
fn speed_of_the_start() {
    use crate::raster::{Painter, Target};
    let mut s = Screen::offline();
    s.app.cfg.nickname = "Tester".into();
    s.app.cfg.bookmarks.push(Bookmark {
        name: "Friends".into(),
        address: "voice.test:1".into(),
        fingerprint: String::new(),
    });
    for scale in [1.0f32, 2.0] {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.set_pixels_per_point(scale);
        let (w, h) = ((360.0 * scale) as usize, (640.0 * scale) as usize);
        let mut painter = Painter::default();
        let mut pixels = vec![0; w * h];
        let mut took = [Duration::ZERO; 3];
        const FRAMES: u32 = 300;
        for i in 0..FRAMES + 30 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 640.0))),
                time: Some(f64::from(i) / 30.0),
                ..RawInput::default()
            };
            let app = &mut s.app;
            let start = Instant::now();
            let out = ctx.run_ui(input, |ui| app.ui(ui));
            let laid = Instant::now();
            let shapes = ctx.tessellate(out.shapes, scale);
            let cut = Instant::now();
            painter.update(out.textures_delta);
            let mut target = Target {
                pixels: &mut pixels,
                width: w,
                height: h,
            };
            painter.paint(&mut target, scale, &shapes, crate::theme::c::BG, i > 0);
            if i >= 30 {
                took[0] += laid - start;
                took[1] += cut - laid;
                took[2] += cut.elapsed();
            }
        }
        let took = took.map(|t| (t / FRAMES).as_micros());
        println!("{w}x{h}: layout, triangles, pixels: {took:?} us");
    }
}

/// More rooms than the window has space for.
fn crowded() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let rooms: Vec<_> = (1..10).map(|i| format!("Room {i}")).collect();
    store.channels_or_init(&rooms).unwrap();
    store
}

/// Not a test: pictures of many rooms above the voice buttons.
#[test]
#[ignore = "writes pictures to the folder TEAMSAY_PICTURES"]
fn pictures_of_the_rooms() {
    let server = Server::start(crowded());
    let mut s = Screen::online(&server, "Tester");
    s.picture("30-rooms");
    s.scrolled("31-rooms-scrolled", 100.0);
    s.app
        .actions
        .push(Action::OpenSettings(SettingsPage::Voice));
    s.scrolled("32-sheet-scrolled", 60.0);
}

#[test]
fn rooms_below_the_edge_are_reached_by_scrolling() {
    let server = Server::start(crowded());
    let mut s = Screen::online(&server, "Tester");
    s.settle();
    let place = |s: &Screen, name: &str| {
        let found = s.texts.iter().find(|(t, _)| t == name);
        found.map(|(_, rect)| rect.center())
    };
    // Next to the voice buttons there is no room to press.
    s.press_at(Pos2::new(40.0, 600.0), PointerButton::Primary);
    s.settle();
    assert_eq!(s.app.online().unwrap().my_channel(), 1);
    for _ in 0..5 {
        s.scroll(500.0);
    }
    let last = place(&s, "Room 9").unwrap();
    assert!(last.y < 520.0, "{last}");
    s.click("Room 9");
    s.settle();
    s.wait("Room 9");
    let start = Instant::now();
    while s.app.online().unwrap().my_channel() == 1 {
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
        s.frame(vec![]);
    }
}

/// Not a test: the pictures of the site and the README, see `scripts/site-pictures.py`.
#[test]
#[ignore = "writes pictures to the folder TEAMSAY_PICTURES"]
fn pictures_of_the_site() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let server = Server::start(store);
    let mut s = Screen::online(&server, "Emma");
    let send = |s: &mut Screen, request| {
        s.app.online().unwrap().link.send(request);
        std::thread::sleep(Duration::from_millis(120));
        s.app.poll();
    };
    let channel = |name: &str, icon, limit, afk, access| Request::CreateChannel {
        settings: ChannelSettings {
            icon,
            limit,
            afk,
            idle_minutes: 30,
            access,
            ..ChannelSettings::named(name)
        },
        password: Password::default(),
    };
    let raider = RoleId(4);
    let token = OwnerToken(token);
    send(&mut s, Request::ClaimOwner { token });
    send(
        &mut s,
        Request::CreateRole(RoleSettings {
            name: "Raider".into(),
            color: 3,
            permissions: [Permission::Speak, Permission::Chat].into_iter().collect(),
        }),
    );
    let role = raider;
    send(&mut s, Request::MoveRole { role, to: 2 });
    let access = Some(vec![raider]);
    send(
        &mut s,
        channel("Raid", ChannelIcon::Sword, 10, false, access),
    );
    send(&mut s, channel("AFK", ChannelIcon::Moon, 0, true, None));
    let people = [
        ("Alex", 1, 2, false),
        ("Noah", 1, 3, true),
        ("Mia", 1, 4, false),
        ("Tim", 2, 4, false),
        ("Liza", 2, 4, false),
        ("Dan", 3, 3, false),
        ("Bob", 1, 3, false),
        ("Kate", 1, 3, false),
        ("Leo", 1, 3, true),
        ("Zoe", 1, 3, false),
    ];
    let mut links = Vec::new();
    for (name, channel, role, muted) in people {
        let l = server.link(name, &key()).unwrap();
        let (user, role) = (l.welcome.user_id, RoleId(role));
        send(&mut s, Request::SetRole { user, role });
        l.send(Request::Join { channel });
        l.send(Request::SetState {
            muted,
            deafened: false,
        });
        links.push(l);
    }
    let Conn::Online(o) = &mut s.app.conn else {
        unreachable!()
    };
    o.server_name = "Our team".into();
    let calm = |s: &mut Screen| {
        std::thread::sleep(Duration::from_millis(200));
        s.app.poll();
        s.app.log.clear();
        s.app.live.ping = 24;
        s.app.ping_at = Some(Instant::now() + Duration::from_secs(60));
    };
    calm(&mut s);
    let voice = Arc::clone(&s.app.shared.stats);
    voice.transmitting.store(true, Ordering::Relaxed);
    s.picture("rooms");
    voice.transmitting.store(false, Ordering::Relaxed);

    for (who, text) in [
        (Some(0), "Hi everyone!"),
        (Some(1), "We start in five minutes"),
        (Some(2), "I am here already"),
        (None, "Tim and Liza are in Raid"),
        (None, "Come over, we are waiting"),
        (Some(4), "The boss is ready. Are you?"),
        (Some(0), "On my way"),
    ] {
        let from: Option<&Link> = who.map(|i: usize| &links[i]);
        match from {
            Some(l) => {
                l.say(ChatTarget::Server, text.into());
                std::thread::sleep(Duration::from_millis(120));
                s.app.poll();
            }
            None => {
                s.app
                    .online()
                    .unwrap()
                    .link
                    .say(ChatTarget::Server, text.into());
                std::thread::sleep(Duration::from_millis(120));
                s.app.poll();
            }
        }
    }
    for line in &mut s.app.log {
        line.time = (21, 40);
    }
    s.app.actions.push(Action::ShowChat(true));
    s.picture("chat");
    s.app.actions.push(Action::ShowChat(false));
    s.app
        .actions
        .push(Action::OpenSettings(SettingsPage::Profile));
    s.app.cfg.nickname = "Emma".into();
    s.picture("avatar");

    let (lobbies, _links) = busy_lobbies();
    let mut s = Screen::offline();
    s.app.lobbies.server.clone_from(&lobbies.address);
    s.app.cfg.nickname = "Emma".into();
    s.app.cfg.face = Some(17);
    s.app.cfg.bookmarks.push(Bookmark {
        name: "Our team".into(),
        address: "voice.example.org".into(),
        fingerprint: String::new(),
    });
    s.wait("Night raid");
    s.picture("lobbies");
}

/// A small server for lobbies; the real one is a program of its own.
struct LobbyServer {
    rt: tokio::runtime::Runtime,
    address: String,
    places: Arc<std::sync::Mutex<Places>>,
}

/// Id, name and the lobby itself.
type Places = Vec<(String, String, Arc<Relay>)>;

impl LobbyServer {
    fn start() -> Self {
        use teamsay_protocol::control::lobby::{
            Created, Listing, Lobby, LobbyAsk, from_server_name,
        };
        use teamsay_transport::control::{read_frame, write_frames};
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
        let places = Arc::<std::sync::Mutex<Places>>::default();
        let all = Arc::clone(&places);
        let serve = async move |incoming, all: Arc<std::sync::Mutex<Places>>| {
            let conn = teamsay_transport::accept(incoming).await.ok()?;
            let asked = teamsay_transport::asked_name(&conn);
            if let Some(id) = asked.and_then(|n| from_server_name(&n)) {
                let find = |p: &Places| Some(p.iter().find(|p| p.0 == id)?.2.clone());
                let relay = find(&all.lock().unwrap());
                match relay {
                    Some(relay) => relay.attend(conn).await,
                    None => conn.close(teamsay_transport::CLOSE_NO_LOBBY.into(), b""),
                }
                return Some(());
            }
            let (mut send, mut recv) = conn.accept_bi().await.ok()?;
            let mut buf = Vec::new();
            read_frame(&mut recv, &mut buf).await.ok()?;
            let ask = LobbyAsk::decode(&buf).ok()?;
            buf.clear();
            match ask {
                LobbyAsk::List => loop {
                    let list = {
                        let all = all.lock().unwrap();
                        let shown = all.iter().map(|(id, name, relay)| Lobby {
                            id: id.clone(),
                            name: name.clone(),
                            people: relay.peer_count() as u16,
                            limit: 50,
                            locked: relay.locked(),
                        });
                        Listing(shown.collect())
                    };
                    buf.clear();
                    list.encode_frame(&mut buf);
                    write_frames(&mut send, &buf).await.ok()?;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                },
                LobbyAsk::Create(new) => {
                    let mut store = Store::open_in_memory().unwrap();
                    store.found(&new.owner, &new.password).unwrap();
                    let id = Self::add(&all, &new.name, store);
                    Created::Done(id).encode_frame(&mut buf);
                }
            }
            write_frames(&mut send, &buf).await.ok()?;
            send.finish().ok()?;
            conn.closed().await;
            Some(())
        };
        rt.spawn(async move {
            while let Some(incoming) = ep.accept().await {
                tokio::spawn(serve(incoming, Arc::clone(&all)));
            }
        });
        Self {
            rt,
            address,
            places,
        }
    }

    fn add(places: &std::sync::Mutex<Places>, name: &str, store: Store) -> String {
        let cfg = RelayConfig {
            server_name: name.into(),
            channels: vec!["Main room".into()],
            ..RelayConfig::default()
        };
        let mut all = places.lock().unwrap();
        let id = format!("k7f3q{}", all.len() + 2);
        all.push((id.clone(), name.into(), Relay::new(cfg, store).unwrap()));
        id
    }
}

#[test]
fn a_lobby_is_made_found_and_entered_from_the_first_screen() {
    let server = LobbyServer::start();
    let mut s = Screen::offline();
    s.app.lobbies.server.clone_from(&server.address);
    // It is seen without scrolling.
    s.wait("Public lobbies");
    s.scroll(900.0);
    s.wait("Nobody is here yet. Create a lobby and invite your friends.");
    // Nobody has a nickname yet; that is said at the top.
    s.click("Create a lobby");
    s.wait("Nickname: 1 to 32 characters, no control characters");
    s.app.connect.nickname = "Anna".into();
    s.scroll(900.0);
    s.click("Create a lobby");
    s.wait("New lobby");
    s.fill("without it anybody can join", "secret");
    s.click("Create");
    s.wait("Main room");
    let address = format!("{}:k7f3q2", server.address);
    let o = s.app.online().unwrap();
    assert_eq!((&*o.server_name, &*o.address), ("Anna’s lobby", &*address));
    assert_eq!(o.role(), RoleId::OWNER);
    // It will be gone, so it is not one of the user's servers.
    assert!(s.app.cfg.bookmarks.is_empty());
    assert!(s.app.known.get(&certificate_key(&address)).is_some());
    s.app.copy_invite();
    assert!(s.app.clipboard.take().unwrap().contains(":k7f3q2/"));

    let mut other = Screen::offline();
    other.app.lobbies.server.clone_from(&server.address);
    other.app.cfg.nickname = "Boris".into();
    other.wait("Public lobbies");
    other.wait("1/50");
    other.click("Anna’s lobby");
    other.wait("Password of the lobby");
    other.frame(vec![Input::Text("secret".into())]);
    other.click("Join");
    s.wait("Boris");
    other.wait("Main room");
    assert_ne!(other.app.online().unwrap().role(), RoleId::OWNER);
    other.menu();
    other.wait("Invite friends");
    assert!(!other.shows("Become owner"));

    // Closed: said once, without the form for an address.
    let relay = Arc::clone(&server.places.lock().unwrap()[0].2);
    server.places.lock().unwrap().clear();
    relay.close(teamsay_transport::CLOSE_NO_LOBBY);
    other.wait("Connection closed: this lobby is closed");
    s.wait("Connection closed: this lobby is closed");
    let gone = s.app.lobby_place("k7f3q2", "Gone".into());
    s.app.actions.push(Action::EnterLobby(gone));
    s.wait("this lobby is closed");
    assert!(s.app.connect.address.is_empty());
    drop(server.rt);
}

#[test]
fn five_lobbies_are_shown_as_they_change_and_all_can_be_searched() {
    let server = LobbyServer::start();
    for i in 0..9 {
        let store = Store::open_in_memory().unwrap();
        // Ids of six letters: one digit is left for the number.
        LobbyServer::add(&server.places, &format!("Lobby {i}"), store);
        server.places.lock().unwrap()[i].0 = format!("k7f3{}{}", 2 + i / 5, 2 + i % 5);
    }
    let mut s = Screen::offline();
    s.app.lobbies.server.clone_from(&server.address);
    s.wait("Lobby 0");
    s.scroll(900.0);
    s.wait("Lobby 4");
    assert!(!s.shows("Lobby 5"));
    // Without asking again.
    server.places.lock().unwrap().remove(0);
    s.wait("Lobby 5");
    assert!(!s.shows("Lobby 0"));
    s.click("Find a lobby");
    s.wait("Name of the lobby");
    s.settle();
    s.frame(vec![Input::Text("LOBBY 8".into())]);
    s.settle();
    let rows = s.texts.iter().filter(|(t, _)| t == "0/50").count();
    // Five of the first screen are under the sheet.
    assert!(s.shows("Lobby 8") && rows <= 6);
    s.frame(vec![Input::Text("!".into())]);
    s.wait("No such lobby");
    server.places.lock().unwrap()[0].1 = "Lobby 8!".into();
    s.wait("Lobby 8!");
    // The connection ends when nobody looks.
    assert!(s.app.lobbies_watched());
    s.app.note_hidden();
    assert!(!s.app.lobbies_watched());
}

/// Lobbies with people in them, for pictures.
fn busy_lobbies() -> (LobbyServer, Vec<Link>) {
    let server = LobbyServer::start();
    let names = ["Night raid", "Friday chess", "Looking for two more", "Duo"];
    let mut links = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let mut store = Store::open_in_memory().unwrap();
        let password = if i == 1 { "x" } else { "" };
        store.found(&[1; 32], &Password(password.into())).unwrap();
        let id = LobbyServer::add(&server.places, name, store);
        for n in 0..(4 - i) {
            let who = Who {
                nickname: format!("P{n}"),
                key: key(),
                password: Password(password.into()),
            };
            let address = format!("{}:{id}", server.address);
            let stats = Arc::new(Stats::default());
            let wake: Wake = Arc::new(|| {});
            let link = Link::connect(&address, Trust::FirstUse, who, stats, || None, wake);
            links.push(server.rt.block_on(link).unwrap());
        }
    }
    (server, links)
}

/// Not a test: pictures of the first screen with lobbies.
#[test]
#[ignore = "writes pictures to the folder TEAMSAY_PICTURES"]
fn pictures_of_the_lobbies() {
    let (server, _links) = busy_lobbies();
    let mut s = Screen::offline();
    s.app.lobbies.server.clone_from(&server.address);
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(10));
        s.frame(vec![]);
    }
    s.picture("40-lobbies-first");
    s.scrolled("41-lobbies-first-scrolled", 500.0);
    s.app.cfg.nickname = "Emma".into();
    s.app.cfg.face = Some(17);
    s.app.cfg.bookmarks.push(Bookmark {
        name: "Friends".into(),
        address: "voice.test:1".into(),
        fingerprint: String::new(),
    });
    s.app.connect.open = false;
    s.picture("42-lobbies");
    s.app.actions.push(Action::NewLobby);
    s.picture("43-new-lobby");
    s.app.admin_dialog = None;
    s.app.actions.push(Action::FindLobby);
    s.picture("44-find-lobby");
}

#[test]
fn codes_are_compared_and_imitators_noticed() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let tim = server.link("Tim", &key()).unwrap();
    s.wait("Tim");
    let user = tim.welcome.user_id;
    s.app.actions.push(Action::Open(Sheet::User(user)));
    s.wait("Safety code");
    assert!(!s.shows("code compared"));
    s.click("Safety code");
    // What Tim sees is made of the same two keys.
    let mine = s.app.online().unwrap().link.identity;
    let code = teamsay_transport::seal::safety_code(&tim.identity, &mine);
    s.wait(&code[..4].join("  "));
    if std::env::var_os("TEAMSAY_PICTURES").is_some() {
        s.picture("code");
    }
    s.click("The codes match");
    s.wait("code compared");
    s.app.actions.push(Action::Open(Sheet::Code(user)));
    s.wait("Remove the mark");

    // Somebody else comes under this name.
    tim.disconnect();
    let start = Instant::now();
    while s.app.online().unwrap().users.contains_key(&user) {
        assert!(start.elapsed() < Duration::from_secs(3));
        s.frame(vec![]);
    }
    let _other = server.link("tim", &key()).unwrap();
    let start = Instant::now();
    while !s.app.log.iter().any(|l| l.text.contains("another key")) {
        assert!(start.elapsed() < Duration::from_secs(3), "no warning");
        s.frame(vec![]);
    }
    assert!(!s.app.log.iter().any(|l| l.text.contains("not genuine")));
}

#[test]
fn a_key_that_is_not_genuine_is_told() {
    let server = Server::start(Store::open_in_memory().unwrap());
    let mut s = Screen::online(&server, "Tester");
    let addr = server.address.parse().unwrap();
    let (_ep, conn, _control) = server.rt.block_on(async {
        let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
        let pin = server.id.fingerprint();
        let conn = teamsay_transport::connect(&ep, addr, "localhost", pin).await;
        let conn = conn.unwrap();
        // It signs for no server.
        let control = teamsay_transport::control::hello(&conn, "Mallory", &key()).await;
        (ep, conn, control.unwrap())
    });
    let start = Instant::now();
    while !s.app.log.iter().any(|l| l.text.contains("not genuine")) {
        assert!(start.elapsed() < Duration::from_secs(3), "no warning");
        s.frame(vec![]);
    }
    let user = *s.app.online().unwrap().doubtful.iter().next().unwrap();
    s.app.actions.push(Action::Open(Sheet::User(user)));
    s.wait("key not genuine");
    assert!(!s.shows("Safety code"));
    drop(conn);
}
