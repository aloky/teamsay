//! The client's state and what changes it. Drawing is in [`view`].

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender as Outbox, TryRecvError};
use std::time::{Duration, Instant};

use crate::revival::Revival;
use teamsay_protocol::channel::{ChannelIcon, ChannelSettings, Password};
use teamsay_protocol::control::{
    Channel, ChatTarget, ErrorCode, LeaveCause, OwnerToken, Request, StateEvent, User,
    validate_chat, validate_nickname,
};
use teamsay_protocol::moderation::{
    AuditAction, AuditEntry, Ban, PAGE_SIZE, Permission, Permissions, Role, RoleId, RoleSettings,
    Roles, validate_reason,
};
use teamsay_session::audio::{Audio, AudioSettings, Shared};
use teamsay_session::link::{
    Event, Link, NoLobby, Removed, Replaced, RequestError, Wake, Who, certificate_key, server_key,
};
use teamsay_session::pipeline::Sound;
use teamsay_session::ptt::PttKey;
use teamsay_transport::{Fingerprint, Trust};

use crate::compared::Compared;
use crate::config::{Bookmark, Config, Corner, DEFAULT_PTT, OverlayMode};
use crate::known::KnownServers;
use crate::lang::{self, tf, tr};
use crate::overlay::Person;
use crate::reel::Reel;
use crate::theme::c;

#[path = "view.rs"]
mod view;
use view::time_left;
#[path = "start.rs"]
mod start;
use start::{Check, InviteDialog, KeyDialog, News, Update};
#[path = "server_update.rs"]
mod server_update;

#[path = "lobbies.rs"]
mod lobbies;
use lobbies::{Lobbies, is_lobby};
#[path = "looks.rs"]
mod looks;
#[path = "safety.rs"]
mod safety;

#[path = "toasts.rs"]
mod toasts;

#[path = "settings.rs"]
mod settings;
use server_update::Upkeep;
use toasts::{Note, Toast, Topic};

const MAX_LOG: usize = 500;
const PING_EVERY: Duration = Duration::from_secs(2);

/// What a menu at the bottom of the window is about.
#[derive(Clone, PartialEq, Eq)]
enum Sheet {
    /// The server.
    Main,
    /// What only some may do with the server.
    Manage,
    /// The user and this app.
    Own,
    Channel(u32),
    User(u32),
    /// Another role for a user.
    GiveRole(u32),
    /// To compare with a user, so that nobody is in between.
    Code(u32),
    Roles,
    Role(RoleId),
    /// The user's key, to take to another computer.
    Key,
    /// A saved server, by its address.
    Saved(String),
    /// All public lobbies, to look for one.
    Lobbies,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Server,
    Channel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Info,
    Error,
    Chat,
}

struct Line {
    tab: Tab,
    kind: Kind,
    from: Option<Sender>,
    text: String,
    /// Local hours and minutes.
    time: (u8, u8),
    since: Instant,
}

/// Who wrote a message, as they were called then.
struct Sender {
    id: u32,
    name: String,
    me: bool,
}

struct Online {
    link: Link,
    audio: Option<Audio>,
    address: String,
    /// What was asked for, to retry after trusting a changed certificate.
    bookmark: Bookmark,
    /// The connection is lost and this attempt to restore it is under way.
    reconnecting: Option<u32>,
    me: u32,
    server_name: String,
    /// The server has a password.
    locked: bool,
    roles: Roles,
    channels: Vec<Channel>,
    users: BTreeMap<u32, User>,
    upkeep: Upkeep,
    looks: looks::Looks,
    /// Whose encryption key is not genuine.
    doubtful: HashSet<u32>,
}

impl Online {
    /// The role whose rights to offer in the interface; the server checks again. None, if
    /// nothing can be done now.
    fn role(&self) -> RoleId {
        /// Never given to a role.
        const NONE: RoleId = RoleId(u32::MAX);
        match self.users.get(&self.me) {
            Some(u) if self.reconnecting.is_none() => u.role,
            _ => NONE,
        }
    }

    fn can(&self, p: Permission) -> bool {
        self.roles.can(self.role(), p)
    }

    /// Whether `p` can be used on `u`.
    fn can_over(&self, p: Permission, u: &User) -> bool {
        self.roles.can_over(self.role(), p, u.role)
    }

    /// The user's role does not let them talk.
    fn mute_role(&self) -> bool {
        let me = self.users.get(&self.me);
        me.is_some_and(|u| !self.roles.can(u.role, Permission::Speak))
    }

    /// The channel is for other roles.
    fn no_access(&self, c: &Channel) -> bool {
        let access = c.settings.access.as_ref();
        self.reconnecting.is_none()
            && access.is_some_and(|roles| !roles.contains(&self.role()))
            && !self.can(Permission::ChannelEdit)
    }

    fn server_muted(&self) -> bool {
        self.users.get(&self.me).is_some_and(|u| u.server_muted)
    }

    fn my_channel(&self) -> u32 {
        self.users.get(&self.me).map_or(0, |u| u.channel)
    }

    /// The user is in a channel without voice.
    fn afk(&self) -> bool {
        let mine = self.my_channel();
        self.channels.iter().any(|c| c.id == mine && c.settings.afk)
    }

    fn channel_name(&self, id: u32) -> &str {
        self.channels
            .iter()
            .find(|c| c.id == id)
            .map_or("?", |c| c.settings.name.as_str())
    }

    fn nick(&self, id: u32) -> String {
        self.users
            .get(&id)
            .map_or_else(|| format!("#{id}"), |u| u.nickname.clone())
    }
}

enum Conn {
    Idle,
    Connecting {
        address: String,
        /// What was asked for, to retry after trusting a changed certificate.
        bookmark: Bookmark,
        /// With a password.
        asked: bool,
        first_use: bool,
        result: Receiver<anyhow::Result<Link>>,
    },
    Online(Box<Online>),
}

#[derive(Default)]
struct ConnectForm {
    /// Shown instead of the saved servers.
    open: bool,
    address: String,
    fingerprint: String,
    nickname: String,
    error: Option<String>,
    /// The error is new and may be out of sight.
    look: bool,
    /// The first avatar is chosen here.
    reel: Option<Reel>,
}

/// The server presented another certificate than the remembered one (PRD §10).
struct CertChanged {
    bookmark: Bookmark,
    expected: Fingerprint,
    presented: Fingerprint,
}

impl CertChanged {
    fn from_error(e: &anyhow::Error, bookmark: &Bookmark) -> Option<Self> {
        match e.downcast_ref()? {
            teamsay_transport::TransportError::CertificateChanged {
                expected,
                presented,
            } => Some(Self {
                bookmark: bookmark.clone(),
                expected: *expected,
                presented: *presented,
            }),
            _ => None,
        }
    }
}

/// What belongs to the user and this app; the server has a menu of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    Profile,
    Voice,
    App,
}

struct SettingsForm {
    draft: Config,
    inputs: Vec<String>,
    outputs: Vec<String>,
    page: SettingsPage,
    check: Option<Check>,
    /// The avatars to choose from, once shown.
    reel: Option<Reel>,
}

/// The password of a channel being edited. What it is now is not known here.
#[derive(Clone, Default)]
struct Lock {
    was: bool,
    on: bool,
    password: String,
}

impl Lock {
    fn new(was: bool) -> Self {
        Self {
            was,
            on: was,
            password: String::new(),
        }
    }

    /// As in `Request::EditChannel`; `Err` if a password is still to be typed.
    fn change(&self) -> Result<Option<Password>, ()> {
        let password = Password(self.password.clone());
        match (self.was, self.on) {
            (true, false) => Ok(Some(Password::default())),
            (false, false) => Ok(None),
            (true, true) if password.0.is_empty() => Ok(None),
            (_, true) if password.0.is_empty() || !password.is_valid() => Err(()),
            (_, true) => Ok(Some(password)),
        }
    }
}

/// A window about one administrative action.
#[derive(Clone)]
enum AdminDialog {
    /// A new channel, or the settings of the one with this id.
    Channel {
        id: Option<u32>,
        settings: ChannelSettings,
        lock: Lock,
    },
    ServerPassword(Lock),
    /// The password of a server, to connect.
    Connect {
        bookmark: Bookmark,
        password: String,
        wrong: bool,
    },
    /// A new public lobby.
    Lobby {
        name: String,
        /// Empty: none.
        password: String,
        listed: bool,
    },
    /// The password of a channel, to enter it.
    Enter {
        channel: u32,
        name: String,
        password: String,
    },
    Delete {
        channel: u32,
        name: String,
    },
    Claim {
        token: String,
    },
    Kick {
        user: u32,
        name: String,
        reason: String,
    },
    /// `minutes` 0: forever.
    Ban {
        user: u32,
        name: String,
        reason: String,
        minutes: u32,
    },
    Transfer {
        user: u32,
        name: String,
    },
    /// A new role, or the settings of the one with this id.
    Role {
        id: Option<RoleId>,
        settings: RoleSettings,
        /// Each permission is chosen by itself.
        exact: bool,
    },
    DeleteRole {
        role: RoleId,
        name: String,
    },
    UpdateServer,
}

/// Ban durations offered, in minutes; 0: forever.
fn ban_terms() -> [(u32, &'static str); 5] {
    [
        (60, tr("1 hour", "1 час")),
        (24 * 60, tr("1 day", "1 день")),
        (7 * 24 * 60, tr("7 days", "7 дней")),
        (30 * 24 * 60, tr("30 days", "30 дней")),
        (0, tr("forever", "навсегда")),
    ]
}

/// A window with a list from the server, loaded page by page.
enum ListWindow {
    Bans(Pages<Ban>),
    Audit(Pages<AuditEntry>),
}

struct Pages<T> {
    /// `None` until the first page arrives.
    items: Option<Vec<T>>,
    /// The last page was full: there may be another.
    more: bool,
}

impl<T> Default for Pages<T> {
    fn default() -> Self {
        Self {
            items: None,
            more: false,
        }
    }
}

impl<T> Pages<T> {
    /// `before` 0 starts the list anew.
    fn add(&mut self, before: u32, page: Vec<T>) {
        self.more = page.len() == PAGE_SIZE;
        match &mut self.items {
            Some(items) if before != 0 => items.extend(page),
            items => *items = Some(page),
        }
    }
}

/// Something the user asked for; applied after drawing to keep borrows simple.
enum Action {
    OpenConnect,
    Connect(Bookmark),
    /// With the server's password.
    ConnectWith(Bookmark, Password),
    EnterLobby(Bookmark),
    /// Asks what it is to be like.
    NewLobby,
    FindLobby,
    MakeLobby {
        name: String,
        password: Password,
        listed: bool,
    },
    Disconnect,
    Quit,
    Forget(String),
    ToggleMute,
    ToggleDeafen,
    OpenSettings(SettingsPage),
    CopyInvite,
    CopyKey,
    EnterKey,
    InstallUpdate,
    UpdateServer,
    SetVolume {
        user: u32,
        percent: u16,
        /// The slider was let go.
        done: bool,
    },
    Join(u32),
    Open(Sheet),
    ShowChat(bool),
    SendChat,
    OpenAdmin(AdminDialog),
    /// To the server as is.
    Ask(Request),
    OpenBans,
    OpenAudit,
    /// The safety codes are the same, or no longer thought to be.
    Compared(u32, bool),
}

/// What the drawn title bar and edges ask of the window; the shell does it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowRequest {
    Move,
    /// Drag an edge or a corner; -1 is left or top, 1 is right or bottom.
    Resize {
        x: i8,
        y: i8,
    },
    Hide,
    /// Fill the screen, or go back.
    Enlarge,
    Close,
}

/// What changes on the screen without an event.
#[derive(Default, PartialEq)]
struct Live {
    talking: Vec<u32>,
    /// In milliseconds, renewed every [`PING_EVERY`].
    ping: u128,
}

pub struct App {
    rt: tokio::runtime::Runtime,
    /// Wakes the event loop (and repaints the window, if any) after network events.
    wake: Wake,
    /// Window title wanted by the app; the shell applies it.
    pub title: String,
    pub window_requests: Vec<WindowRequest>,
    /// The window fills the screen; set by the shell.
    pub enlarged: bool,
    /// Set when the user chose to quit.
    pub quit: bool,
    /// The first closing of the window: what it is to do.
    closing: bool,
    /// The server that the messages are from.
    log_of: String,
    cfg: Config,
    shared: Shared,
    conn: Conn,
    sheet: Option<Sheet>,
    /// The chat takes the place of the channels.
    chat_open: bool,
    /// Where the chat ends, while it follows the new messages.
    chat_end: Option<f32>,
    /// Shows every event in the chat, not only the last ones of a row.
    all_events: bool,
    tab: Tab,
    /// New messages in each [`Tab`].
    unread: [bool; 2],
    /// The last events, shown for a moment.
    toasts: Vec<Toast>,
    toast_id: u64,
    live: Live,
    ping_at: Option<Instant>,
    revival: Revival,
    chat_input: String,
    log: Vec<Line>,
    connect: ConnectForm,
    settings: Option<SettingsForm>,
    actions: Vec<Action>,
    /// Loaded on the first connect.
    identity: Option<crate::identity::Identity>,
    known: KnownServers,
    /// Whom the user has compared safety codes with.
    compared: Compared,
    cert_changed: Option<CertChanged>,
    admin_dialog: Option<AdminDialog>,
    list_window: Option<ListWindow>,
    invite: Option<InviteDialog>,
    key_dialog: Option<KeyDialog>,
    /// The question before the key is copied is open.
    copying_key: bool,
    /// To be copied with the next frame.
    clipboard: Option<String>,
    lobbies: Lobbies,
    update: Update,
    /// How often a server was asked about its version.
    questions: u32,
    update_looked: Option<Instant>,
    news: (Outbox<News>, Receiver<News>),
    /// Start again with these arguments after quitting.
    pub restart: Option<Vec<String>>,
    /// The window is closed; TeamSay is in the tray.
    pub hidden: bool,
}

impl App {
    pub fn new(wake: Wake) -> Self {
        Self::with(Config::load(), KnownServers::load(), wake)
    }

    fn with(cfg: Config, known: KnownServers, wake: Wake) -> Self {
        lang::set(cfg.language);
        // One worker: the network task does little work per packet.
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let shared = Shared::default();
        shared
            .gate
            .muted
            .store(cfg.muted || cfg.deafened, Ordering::Relaxed);
        shared
            .control
            .set_gain(if cfg.deafened { 0.0 } else { 1.0 });
        shared.control.even.store(cfg.even, Ordering::Relaxed);
        let connect = ConnectForm {
            nickname: cfg.nickname.clone(),
            ..ConnectForm::default()
        };
        Self {
            rt,
            wake,
            title: "TeamSay".into(),
            window_requests: Vec::new(),
            enlarged: false,
            quit: false,
            closing: false,
            log_of: String::new(),
            cfg,
            shared,
            conn: Conn::Idle,
            sheet: None,
            chat_open: false,
            chat_end: Some(0.0),
            all_events: false,
            tab: Tab::Server,
            unread: [false; 2],
            toasts: Vec::new(),
            toast_id: 0,
            live: Live::default(),
            ping_at: None,
            chat_input: String::new(),
            log: Vec::new(),
            connect,
            settings: None,
            actions: Vec::new(),
            identity: None,
            known,
            compared: Compared::load(),
            cert_changed: None,
            admin_dialog: None,
            list_window: None,
            invite: None,
            key_dialog: None,
            copying_key: false,
            clipboard: None,
            lobbies: Lobbies::default(),
            update: Update::None,
            questions: 0,
            update_looked: None,
            revival: Revival::default(),
            news: std::sync::mpsc::channel(),
            restart: None,
            hidden: false,
        }
    }

    /// See [`crate::single::claim`]; uses the app's runtime.
    pub fn claim_single_instance(
        &self,
        link: Option<&str>,
        replacing: bool,
        on_open: impl Fn(Option<String>) + Send + Sync + 'static,
    ) -> bool {
        crate::single::claim(&self.rt, link, replacing, on_open)
    }

    /// Connects as soon as the window is up (command line `--connect`).
    pub fn connect_on_start(&mut self, b: Bookmark, nick: Option<String>) {
        if let Some(n) = nick {
            self.connect.nickname.clone_from(&n);
            self.cfg.nickname = n;
        }
        self.actions.push(Action::Connect(b));
        // Runs now: with --tray there may be no frame for a long time.
        self.run_actions();
    }

    fn audio_settings(&self) -> AudioSettings {
        let name = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
        AudioSettings {
            input: name(&self.cfg.input),
            output: name(&self.cfg.output),
            ptt: if self.cfg.ptt.is_empty() {
                None
            } else {
                self.cfg.ptt.parse::<PttKey>().ok()
            },
            voice: self.cfg.voice.then(|| f32::from(self.cfg.threshold)),
            denoise: self.cfg.denoise,
            echo: self.cfg.echo,
            ..AudioSettings::default()
        }
    }

    fn online(&self) -> Option<&Online> {
        match &self.conn {
            Conn::Online(o) => Some(o),
            _ => None,
        }
    }

    fn push(&mut self, tab: Tab, kind: Kind, from: Option<Sender>, text: String) {
        let noted = match &from {
            Some(from) => Self::said(from, tab, &text),
            None => (Note::plain(kind, text.clone()), None),
        };
        self.push_noted(tab, kind, from, text, noted);
    }

    /// `text` goes to the chat, the note is shown where the chat is not.
    fn push_noted(
        &mut self,
        tab: Tab,
        kind: Kind,
        from: Option<Sender>,
        text: String,
        (note, topic): (Note, Option<Topic>),
    ) {
        let seen = self.chat_open && self.tab == tab;
        if !seen && kind == Kind::Chat {
            self.unread[tab as usize] = true;
            if !self.chat_open {
                self.tab = tab;
            }
        }
        if !seen && self.online().is_some() {
            self.toast(note, topic);
        }
        self.write(tab, kind, from, text);
    }

    /// Into the chat.
    fn write(&mut self, tab: Tab, kind: Kind, from: Option<Sender>, text: String) {
        self.log.push(Line {
            tab,
            kind,
            from,
            text,
            time: crate::platform::local_time(),
            since: Instant::now(),
        });
        if self.log.len() > MAX_LOG {
            self.log.drain(..self.log.len() - MAX_LOG);
        }
    }

    fn info(&mut self, text: String) {
        self.push(Tab::Server, Kind::Info, None, text);
    }

    fn error(&mut self, text: String) {
        self.push(Tab::Server, Kind::Error, None, text);
    }

    fn save_config(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.error(tf!(
                "Could not save the settings: {e}",
                "Не удалось сохранить настройки: {e}"; e));
        }
    }

    // ----- connection -----

    fn start_connect(&mut self, b: Bookmark, password: Password) {
        let asked = !password.0.is_empty();
        // A fingerprint given by hand pins; otherwise the one remembered from the
        // first connection; otherwise this is the first connection (ADR-0010).
        let key = certificate_key(&b.address);
        let trust = if b.fingerprint.trim().is_empty() {
            self.known.get(&key).map_or(Trust::FirstUse, Trust::Pinned)
        } else {
            match b.fingerprint.trim().parse() {
                Ok(p) => Trust::Pinned(p),
                Err(_) => {
                    self.connect.address = b.address;
                    self.connect.fingerprint = b.fingerprint;
                    self.connect.error = Some(
                        tr(
                            "Invalid certificate fingerprint",
                            "Неверный отпечаток сертификата",
                        )
                        .into(),
                    );
                    self.connect.open = true;
                    return;
                }
            }
        };
        let Some(nickname) = validate_nickname(&self.cfg.nickname) else {
            self.connect.address = b.address;
            self.connect.fingerprint = b.fingerprint;
            self.connect.error = Some(
                tr(
                    "Enter a nickname: 1 to 32 characters",
                    "Укажите ник: от 1 до 32 символов",
                )
                .into(),
            );
            self.connect.open = true;
            return;
        };
        self.disconnect(false);
        self.connect.error = None;
        if self.identity.is_none() {
            let id = crate::identity::load_or_create();
            if let Some(p) = &id.problem {
                self.error(tf!(
                    "Your user key is not saved in the system's credential store ({p}). Servers will see you as a new user after every start.", "Ключ пользователя не сохранён в системном хранилище ({p}). \
                     Серверы увидят вас как нового пользователя при каждом запуске."; p));
            }
            self.identity = Some(id);
        }
        let key = Arc::clone(&self.identity.as_ref().expect("loaded above").key);
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = Arc::clone(&self.wake);
        let done = Arc::clone(&self.wake);
        let stats = Arc::clone(&self.shared.stats);
        let input_idle = crate::platform::input_idle;
        let who = Who {
            nickname,
            key,
            password,
        };
        let address = b.address.trim().to_owned();
        // What was said on one server is not for the next one.
        let server = server_key(&address);
        if self.log_of != server {
            self.log.clear();
            self.chat_input.clear();
            self.unread = [false; 2];
            self.log_of = server;
        }
        let addr = address.clone();
        self.rt.spawn(async move {
            let r = Link::connect(&addr, trust, who, stats, input_idle, wake).await;
            let _ = tx.send(r);
            done();
        });
        self.info(tf!("Connecting to {address}…", "Подключение к {address}…"; address));
        self.conn = Conn::Connecting {
            address,
            bookmark: b,
            asked,
            first_use: trust == Trust::FirstUse,
            result: rx,
        };
    }

    fn on_connected(&mut self, mut link: Link, address: String, bookmark: Bookmark) {
        let w = link.welcome.clone();
        let users = w.users.iter().map(|u| (u.id, u.clone())).collect();
        let mut audio = None;
        self.revival = Revival::default();
        if let Some(rx) = link.incoming.take() {
            match Audio::start(
                &self.audio_settings(),
                link.outgoing.clone(),
                rx,
                &self.shared,
            ) {
                Ok(a) => audio = Some(a),
                Err((e, rx)) => {
                    link.incoming = Some(rx);
                    self.revival.told = true;
                    let e = format!("{e:#}");
                    self.error(tf!(
                        "Audio did not start: {e}. Check the devices in the settings.",
                        "Звук не запущен: {e}. Проверьте устройства в настройках."; e));
                }
            }
        }
        if self.cfg.muted || self.cfg.deafened {
            link.send(Request::SetState {
                muted: self.muted(),
                deafened: self.cfg.deafened,
            });
        }
        self.info(tf!("Connected to “{}”", "Подключено к «{}»", w.server_name));
        self.title = format!("{} — TeamSay", w.server_name);
        self.connect.open = false;
        // A lobby will soon be gone.
        if !is_lobby(&address) && !self.cfg.bookmarks.iter().any(|b| b.address == address) {
            self.cfg.bookmarks.push(Bookmark {
                name: w.server_name.clone(),
                address: address.clone(),
                fingerprint: bookmark.fingerprint.clone(),
            });
            self.save_config();
        }
        self.toasts.clear();
        self.conn = Conn::Online(Box::new(Online {
            link,
            audio,
            address,
            bookmark,
            reconnecting: None,
            me: w.user_id,
            server_name: w.server_name,
            locked: w.locked,
            roles: w.roles,
            channels: w.channels,
            users,
            upkeep: Upkeep::default(),
            looks: looks::Looks::default(),
            doubtful: HashSet::new(),
        }));
        self.check_everybody();
        self.ask_faces();
        self.sync_gate();
        self.apply_volumes();
    }

    fn disconnect(&mut self, log: bool) {
        self.admin_dialog = None;
        self.list_window = None;
        self.sheet = None;
        self.chat_open = false;
        let was = std::mem::replace(&mut self.conn, Conn::Idle);
        if let Conn::Online(o) = was {
            let o = *o;
            if let Some(a) = o.audio {
                a.stop();
            }
            o.link.disconnect();
            if is_lobby(&o.address) {
                // Nobody will have these numbers again.
                self.cfg.volumes.retain(|v| !is_lobby(&v.server));
            }
            self.shared
                .stats
                .transmitting
                .store(false, Ordering::Relaxed);
            if log {
                self.info(tr("Disconnected", "Отключено").into());
            }
            self.title = "TeamSay".into();
            self.sync_gate();
        }
    }

    fn restart_audio(&mut self) {
        self.revival = Revival::default();
        match self.start_audio() {
            Some(Ok(())) => self.tell_devices(),
            Some(Err(e)) => self.tell_no_audio(&e),
            None => {}
        }
    }

    /// Starts the audio again if a device was lost, or if it could not start before. To be
    /// called regularly; true if there is something new to show.
    pub fn watch_audio(&mut self) -> bool {
        let Conn::Online(o) = &self.conn else {
            return false;
        };
        let running = o.audio.as_ref().is_some_and(|a| !a.lost());
        if !self.revival.due(running, Instant::now()) {
            return false;
        }
        let before = self.device_names();
        match self.start_audio() {
            // On the same devices nobody has to know.
            Some(Ok(())) => {
                if std::mem::take(&mut self.revival.told) || before != self.device_names() {
                    self.tell_devices();
                }
            }
            Some(Err(e)) => {
                if !self.revival.told {
                    self.tell_no_audio(&e);
                }
            }
            None => return false,
        }
        true
    }

    fn device_names(&self) -> Option<(String, String)> {
        let a = self.online()?.audio.as_ref()?;
        Some((a.input_name.clone(), a.output_name.clone()))
    }

    fn tell_devices(&mut self) {
        if let Some((input, output)) = self.device_names() {
            self.info(tf!("Audio: {} → {}", "Звук: {} → {}", input, output));
        }
    }

    fn tell_no_audio(&mut self, e: &str) {
        self.revival.told = true;
        self.error(tf!("Audio did not start: {e}", "Звук не запущен: {e}"; e));
    }

    /// Stops the audio if it runs and starts it. None without a connection.
    fn start_audio(&mut self) -> Option<Result<(), String>> {
        let settings = self.audio_settings();
        let Conn::Online(o) = &mut self.conn else {
            return None;
        };
        let rx = match o.audio.take() {
            Some(a) => a.stop(),
            None => o.link.incoming.take()?,
        };
        let started = Audio::start(&settings, o.link.outgoing.clone(), rx, &self.shared);
        Some(match started {
            Ok(a) => {
                o.audio = Some(a);
                Ok(())
            }
            Err((e, rx)) => {
                o.link.incoming = Some(rx);
                let talking = &self.shared.stats.transmitting;
                talking.store(false, Ordering::Relaxed);
                Err(format!("{e:#}"))
            }
        })
    }

    /// Opens or closes the microphone: the user's own choice, a moderator's, their
    /// role or an AFK channel. The server drops such voice anyway.
    fn sync_gate(&self) {
        let silent = |o: &Online| o.server_muted() || o.mute_role() || o.afk();
        // Who checks the microphone talks to themselves.
        let muted = self.muted() || self.checking() || self.online().is_some_and(silent);
        self.shared.gate.muted.store(muted, Ordering::Relaxed);
    }

    fn set_deafened(&mut self, on: bool) {
        self.cfg.deafened = on;
        self.shared.control.set_gain(if on { 0.0 } else { 1.0 });
    }

    fn send_state(&self) {
        if let Some(o) = self.online() {
            o.link.send(Request::SetState {
                muted: self.muted(),
                deafened: self.cfg.deafened,
            });
        }
    }

    /// Applies results and events that arrived since the last call. Called before
    /// each frame and, while the window is closed, whenever the network wakes us.
    pub fn poll(&mut self) {
        self.poll_update();
        if let Conn::Connecting {
            result,
            address,
            bookmark,
            asked,
            first_use,
        } = &self.conn
        {
            match result.try_recv() {
                Ok(Ok(link)) => {
                    let (address, first_use) = (address.clone(), *first_use);
                    let bookmark = bookmark.clone();
                    let key = certificate_key(&address);
                    if self.known.get(&key) != Some(link.fingerprint)
                        && let Err(e) = self.known.remember(&key, link.fingerprint)
                    {
                        self.error(tf!(
                                "Could not save the server's fingerprint: {e}",
                                "Не удалось сохранить отпечаток сервера: {e}"; e));
                    }
                    if first_use {
                        self.info(tf!(
                            "New server: its certificate is remembered ({})",
                            "Новый сервер: сертификат запомнен ({})",
                            short_fp(&link.fingerprint)
                        ));
                    }
                    self.on_connected(link, address, bookmark);
                }
                Ok(Err(e)) => {
                    if let Some(ch) = CertChanged::from_error(&e, bookmark) {
                        self.conn = Conn::Idle;
                        self.certificate_changed(ch);
                        return;
                    }
                    if password_needed(&e) {
                        let (bookmark, wrong) = (bookmark.clone(), *asked);
                        self.conn = Conn::Idle;
                        self.ask_password(bookmark, wrong);
                        return;
                    }
                    let msg = connect_error(&e);
                    if is_lobby(&bookmark.address) {
                        self.conn = Conn::Idle;
                        self.connect.error = Some(msg);
                        return;
                    }
                    if self.connect.address.trim() != bookmark.address.trim() {
                        self.connect.address.clone_from(&bookmark.address);
                        self.connect.fingerprint.clone_from(&bookmark.fingerprint);
                    }
                    self.conn = Conn::Idle;
                    self.error(tf!(
                        "Could not connect: {msg}",
                        "Не удалось подключиться: {msg}"; msg));
                    self.connect.error = Some(msg);
                    self.connect.open = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.conn = Conn::Idle,
            }
        }
        let events: Vec<Event> = match &self.conn {
            Conn::Online(o) => o.link.events.try_iter().collect(),
            _ => return,
        };
        for e in events {
            match e {
                Event::State(e) => {
                    let new = match &e {
                        StateEvent::UserJoined(u) => Some(u.id),
                        _ => None,
                    };
                    self.apply(e);
                    if let Some(user) = new {
                        self.check_keys(&[user]);
                    }
                }
                Event::Snapshot(s) => {
                    self.replace_state(s.locked, s.roles, s.channels, s.users);
                }
                Event::Chat { from, target, text } => {
                    let Some(sender) = self.online().map(|o| Sender {
                        id: from,
                        name: o.nick(from),
                        me: from == o.me,
                    }) else {
                        continue;
                    };
                    self.push(chat_tab(target), Kind::Chat, Some(sender), text);
                }
                Event::ChatLost { from, target } => {
                    let name = self.online().map_or_else(String::new, |o| o.nick(from));
                    let text = tf!(
                        "A message from {name} could not be decrypted",
                        "Сообщение от {name} не удалось расшифровать"; name);
                    self.push(chat_tab(target), Kind::Error, None, text);
                }
                Event::Bans { before, bans } => {
                    if let Some(ListWindow::Bans(p)) = &mut self.list_window {
                        p.add(before, bans);
                    }
                }
                Event::Audit { before, entries } => {
                    if let Some(ListWindow::Audit(p)) = &mut self.list_window {
                        p.add(before, entries);
                    }
                }
                Event::RequestFailed { request, error } => {
                    let shut = error == RequestError::Refused(ErrorCode::WrongPassword);
                    if let (true, Request::Join { channel } | Request::Enter { channel, .. }) =
                        (shut, &request)
                        && let Some(o) = self.online()
                    {
                        self.admin_dialog = Some(AdminDialog::Enter {
                            channel: *channel,
                            name: o.channel_name(*channel).to_owned(),
                            password: String::new(),
                        });
                        if matches!(request, Request::Join { .. }) {
                            continue;
                        }
                    }
                    if matches!(
                        request,
                        Request::ListBans { before: 0 } | Request::ListAudit { before: 0 }
                    ) {
                        self.list_window = None;
                    }
                    let tab = match &request {
                        Request::Chat { target, .. } => chat_tab(*target),
                        _ => Tab::Server,
                    };
                    self.push(tab, Kind::Error, None, request_error(&request, error));
                }
                Event::Reconnecting { attempt, reason } => {
                    if let Conn::Online(o) = &mut self.conn {
                        let first = o.reconnecting.is_none();
                        o.reconnecting = Some(attempt);
                        if first {
                            self.error(tf!(
                                "Connection lost ({reason}), reconnecting…",
                                "Соединение потеряно ({reason}), переподключение…"; reason));
                        }
                    }
                }
                Event::Reconnected(w) => {
                    if let Conn::Online(o) = &mut self.conn {
                        o.reconnecting = None;
                        o.upkeep.forget();
                        o.looks.forget();
                        o.me = w.user_id;
                        o.server_name = w.server_name;
                    }
                    self.replace_state(w.locked, w.roles, w.channels, w.users);
                    self.done(tr("Connection restored", "Соединение восстановлено").into());
                }
                Event::Closed(e) => {
                    let bookmark = self.online().map(|o| o.bookmark.clone());
                    let changed = self
                        .online()
                        .and_then(|o| CertChanged::from_error(&e, &o.bookmark));
                    self.disconnect(false);
                    if let (true, Some(b)) = (password_needed(&e), bookmark) {
                        self.ask_password(b, false);
                        return;
                    }
                    match changed {
                        Some(ch) => self.certificate_changed(ch),
                        None => {
                            let msg = tf!(
                                "Connection closed: {}",
                                "Соединение закрыто: {}",
                                connect_error(&e)
                            );
                            self.connect.error = Some(msg.clone());
                            self.error(msg);
                        }
                    }
                }
            }
        }
        self.ask_server_once();
    }

    fn ask_password(&mut self, bookmark: Bookmark, wrong: bool) {
        self.admin_dialog = Some(AdminDialog::Connect {
            bookmark,
            password: String::new(),
            wrong,
        });
    }

    fn certificate_changed(&mut self, ch: CertChanged) {
        self.cert_changed = Some(ch);
        self.error(
            tr(
                "The server's certificate has changed, connection stopped",
                "Сертификат сервера изменился — подключение остановлено",
            )
            .into(),
        );
    }

    /// Channels and users as the server lists them now.
    fn replace_state(
        &mut self,
        locked: bool,
        roles: Roles,
        channels: Vec<Channel>,
        users: Vec<User>,
    ) {
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        o.locked = locked;
        o.roles = roles;
        o.channels = channels;
        o.users = users.into_iter().map(|u| (u.id, u)).collect();
        self.check_everybody();
        self.ask_faces();
        self.sync_gate();
    }

    fn apply(&mut self, e: StateEvent) {
        // The same as the text, for a notice.
        let note;
        let mut topic = None;
        let mut sound = None;
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        let text = match e {
            StateEvent::ChannelCreated(c) => {
                let t = tf!("Channel “{}” created", "Создан канал «{}»", c.settings.name);
                let new = tr("New channel", "Новый канал").to_owned();
                note = Note::thing(
                    view::channel_icon(c.settings.icon),
                    c.settings.name.clone(),
                    new,
                );
                o.channels.push(c);
                t
            }
            StateEvent::ChannelChanged(new) => {
                let (old, name) = (o.channel_name(new.id), &new.settings.name);
                let what = if old == name {
                    tr("Settings changed", "Настройки изменены").to_owned()
                } else {
                    tf!("before: {old}", "раньше: {old}"; old)
                };
                note = Note::thing(view::channel_icon(new.settings.icon), name.clone(), what);
                let t = if old == name {
                    tf!(
                        "Settings of channel “{name}” changed",
                        "Изменены настройки канала «{name}»"; name)
                } else {
                    tf!(
                        "Channel “{}” is now “{name}”",
                        "Канал «{}» теперь «{name}»",
                        old; name)
                };
                if let Some(c) = o.channels.iter_mut().find(|c| c.id == new.id) {
                    *c = new;
                }
                t
            }
            StateEvent::ChannelMoved { channel, to } => {
                if let Some(from) = o.channels.iter().position(|c| c.id == channel) {
                    let c = o.channels.remove(from);
                    let to = usize::from(to).min(o.channels.len());
                    o.channels.insert(to, c);
                }
                return;
            }
            StateEvent::ChannelDeleted { channel } => {
                let t = tf!(
                    "Channel “{}” deleted",
                    "Канал «{}» удалён",
                    o.channel_name(channel)
                );
                let gone = tr("Channel deleted", "Канал удалён").to_owned();
                note = Note::thing(crate::icon::TRASH, o.channel_name(channel).to_owned(), gone);
                o.channels.retain(|c| c.id != channel);
                if self.sheet == Some(Sheet::Channel(channel)) {
                    self.sheet = None;
                }
                t
            }
            StateEvent::ServerLocked { locked } => {
                o.locked = locked;
                let t = if locked {
                    tr("The server has a new password", "У сервера новый пароль")
                } else {
                    tr(
                        "The server has no password now",
                        "У сервера больше нет пароля",
                    )
                };
                note = Note::thing(crate::icon::LOCK_SIMPLE, o.server_name.clone(), t.into());
                t.into()
            }
            StateEvent::RolesChanged(roles) => {
                o.roles = roles;
                self.sync_gate();
                return;
            }
            StateEvent::UserRole { user, role } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.role = role;
                }
                let name = role_name(&o.roles, role);
                let what = tf!("new role: {name}", "новая роль: {name}"; name);
                let sign = view::role_icon(&o.roles, role).unwrap_or((crate::icon::USER, c::GREY));
                note = Note::person(user, sign, o.nick(user), what);
                if user == o.me {
                    tf!(
                        "Your role is now: {}",
                        "Ваша роль теперь: {}",
                        role_name(&o.roles, role)
                    )
                } else {
                    tf!(
                        "{}: new role, {}",
                        "{}: новая роль — {}",
                        o.nick(user),
                        role_name(&o.roles, role)
                    )
                }
            }
            StateEvent::UserServerMuted { user, muted } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.server_muted = muted;
                }
                let (sign, what) = match (user == o.me, muted) {
                    (true, true) => (
                        (crate::icon::PROHIBIT, c::RED),
                        tr(
                            "A moderator muted you: nobody hears you",
                            "Модератор заглушил вас: вас никто не слышит",
                        ),
                    ),
                    (true, false) => (
                        (crate::icon::MICROPHONE, c::GREEN),
                        tr("A moderator unmuted you", "Модератор вернул вам голос"),
                    ),
                    (false, true) => (
                        (crate::icon::PROHIBIT, c::RED),
                        tr("muted by a moderator", "заглушён модератором"),
                    ),
                    (false, false) => (
                        (crate::icon::MICROPHONE, c::GREEN),
                        tr("can talk again", "снова может говорить"),
                    ),
                };
                note = Note::person(user, sign, o.nick(user), what.into());
                match (user == o.me, muted) {
                    (true, _) => what.into(),
                    (false, true) => tf!(
                        "{} was muted by a moderator",
                        "{} заглушён модератором",
                        o.nick(user)
                    ),
                    (false, false) => {
                        tf!("{} can talk again", "{} снова может говорить", o.nick(user))
                    }
                }
            }
            // One who is here already has another nickname (ADR-0025).
            StateEvent::UserJoined(u) if o.users.contains_key(&u.id) => {
                let t = if u.id == o.me {
                    tf!("Your nickname is now {}", "Теперь ваш ник: {}", u.nickname)
                } else {
                    tf!("{} is now {}", "{} теперь {}", o.nick(u.id), u.nickname)
                };
                let old = o.nick(u.id);
                let what = tf!("before: {old}", "раньше: {old}"; old);
                let sign = (crate::icon::PENCIL_SIMPLE, c::ACCENT);
                note = Note::person(u.id, sign, u.nickname.clone(), what);
                o.users.insert(u.id, u);
                t
            }
            StateEvent::UserJoined(u) => {
                let t = tf!("{} connected", "{} подключился", u.nickname);
                let ch = o.channel_name(u.channel);
                let what = tf!("online · {ch}", "в сети · {ch}"; ch);
                let sign = (crate::icon::SIGN_IN, c::GREEN);
                note = Note::person(u.id, sign, u.nickname.clone(), what);
                topic = Some(Topic::Whereabouts(u.id));
                sound = (u.channel == o.my_channel()).then_some(Sound::Come);
                o.users.insert(u.id, u);
                self.ask_faces();
                t
            }
            StateEvent::UserLeft { user, cause } => {
                let what = match cause {
                    LeaveCause::Left => tr("disconnected", "отключился"),
                    LeaveCause::Kicked => tr("was kicked by a moderator", "выгнан модератором"),
                    LeaveCause::Banned => tr("was banned", "забанен"),
                };
                let t = format!("{} {what}", o.nick(user));
                let sign = match cause {
                    LeaveCause::Left => (crate::icon::SIGN_OUT, c::GREY),
                    _ => (crate::icon::PROHIBIT, c::RED),
                };
                note = Note::person(user, sign, o.nick(user), what.into());
                topic = Some(Topic::Whereabouts(user));
                let was = o.users.remove(&user).map(|u| u.channel);
                sound = (was == Some(o.my_channel())).then_some(Sound::Go);
                if matches!(self.sheet, Some(Sheet::User(u) | Sheet::GiveRole(u) | Sheet::Code(u)) if u == user)
                {
                    self.sheet = None;
                }
                t
            }
            StateEvent::UserMoved { user, channel } => {
                let from = o.users.get(&user).map_or(0, |u| u.channel);
                if let Some(u) = o.users.get_mut(&user) {
                    u.channel = channel;
                }
                let ch = o.channel_name(channel).to_owned();
                topic = Some(Topic::Whereabouts(user));
                if user == o.me {
                    // Seen without a notice.
                    let t = tf!("You joined “{ch}”", "Вы перешли в «{ch}»"; ch);
                    self.sync_gate();
                    return self.write(Tab::Server, Kind::Info, None, t);
                }
                sound = match o.my_channel() {
                    mine if mine == channel => Some(Sound::Come),
                    mine if mine == from => Some(Sound::Go),
                    _ => None,
                };
                note = {
                    let what = if channel == o.my_channel() {
                        let from = o.channel_name(from);
                        tf!("came to you from “{from}”", "теперь с вами, из «{from}»"; from)
                    } else {
                        tf!("now in “{ch}”", "теперь в «{ch}»"; ch)
                    };
                    let sign = (crate::icon::SIGN_IN, c::ACCENT);
                    Note::person(user, sign, o.nick(user), what)
                };
                tf!("{} joined “{ch}”", "{} перешёл в «{ch}»", o.nick(user); ch)
            }
            StateEvent::UserState {
                user,
                muted,
                deafened,
            } => {
                if let Some(u) = o.users.get_mut(&user) {
                    let same = (u.muted, u.deafened) == (muted, deafened);
                    u.muted = muted;
                    u.deafened = deafened;
                    if same {
                        // Somebody has another character (ADR-0026).
                        self.ask_faces();
                    }
                }
                return;
            }
        };
        self.sync_gate();
        self.push_noted(Tab::Server, Kind::Info, None, text, (note, topic));
        if let Some(sound) = sound.filter(|_| self.cfg.sounds && !self.cfg.deafened) {
            self.shared.control.play(sound);
        }
    }

    fn run_actions(&mut self) {
        for a in std::mem::take(&mut self.actions) {
            // A menu is done once something is chosen in it.
            if !matches!(a, Action::SetVolume { .. }) {
                self.sheet = None;
            }
            match a {
                Action::OpenConnect => {
                    if self.connect.nickname.is_empty() {
                        self.connect.nickname = self.cfg.nickname.clone();
                    }
                    self.connect.error = None;
                    self.connect.open = true;
                }
                Action::Connect(b) => self.start_connect(b, Password::default()),
                Action::ConnectWith(b, password) => self.start_connect(b, password),
                Action::EnterLobby(b) => {
                    if self.introduced() {
                        self.start_connect(b, Password::default());
                    }
                }
                Action::NewLobby => self.new_lobby(),
                Action::FindLobby => self.look_for_lobbies(),
                Action::MakeLobby {
                    name,
                    password,
                    listed,
                } => self.make_lobby(name, password, listed),
                Action::Disconnect => self.disconnect(true),
                Action::Quit => self.quit = true,
                Action::Forget(address) => {
                    self.cfg.bookmarks.retain(|b| b.address != address);
                    self.save_config();
                }
                Action::ToggleMute => {
                    self.cfg.muted = !self.muted();
                    // Who wants to talk wants to hear the answer.
                    if !self.cfg.muted && self.cfg.deafened {
                        self.set_deafened(false);
                    }
                    self.sync_gate();
                    self.send_state();
                    self.save_config();
                }
                Action::ToggleDeafen => {
                    self.set_deafened(!self.cfg.deafened);
                    self.sync_gate();
                    self.send_state();
                    self.save_config();
                }
                Action::CopyInvite => self.copy_invite(),
                Action::CopyKey => self.copying_key = true,
                Action::EnterKey => self.key_dialog = Some(KeyDialog::default()),
                Action::InstallUpdate => self.install_update(),
                Action::UpdateServer => self.update_server(),
                Action::SetVolume {
                    user,
                    percent,
                    done,
                } => self.set_volume(user, percent, done),
                Action::OpenSettings(page) => {
                    let names = |v: Vec<teamsay_audio::devices::DeviceInfo>| {
                        v.into_iter().map(|d| d.name).collect()
                    };
                    self.settings = Some(SettingsForm {
                        draft: self.cfg.clone(),
                        inputs: names(teamsay_audio::devices::list_inputs()),
                        outputs: names(teamsay_audio::devices::list_outputs()),
                        page,
                        check: None,
                        reel: None,
                    });
                }
                Action::Join(ch) => {
                    if let Some(o) = self.online()
                        && o.my_channel() != ch
                    {
                        o.link.send(Request::Join { channel: ch });
                    }
                }
                Action::Open(s) => self.sheet = Some(s),
                Action::ShowChat(open) => {
                    self.chat_open = open;
                    self.chat_end = Some(0.0);
                    self.all_events = false;
                }
                Action::OpenAdmin(d) => self.admin_dialog = Some(d),
                Action::Ask(r) => {
                    if let Some(o) = self.online() {
                        o.link.send(r);
                    }
                }
                Action::OpenBans => {
                    self.list_window = Some(ListWindow::Bans(Pages::default()));
                    self.actions
                        .push(Action::Ask(Request::ListBans { before: 0 }));
                }
                Action::Compared(user, same) => self.set_compared(user, same),
                Action::OpenAudit => {
                    self.list_window = Some(ListWindow::Audit(Pages::default()));
                    self.actions
                        .push(Action::Ask(Request::ListAudit { before: 0 }));
                }
                Action::SendChat => {
                    let target = match self.tab {
                        Tab::Server => ChatTarget::Server,
                        Tab::Channel => ChatTarget::Channel,
                    };
                    if let (Some(o), Some(text)) = (
                        self.online().filter(|o| o.reconnecting.is_none()),
                        validate_chat(&self.chat_input),
                    ) {
                        o.link.say(target, text);
                        self.chat_input.clear();
                        self.chat_end = Some(0.0);
                    }
                }
            }
        }
    }

    /// Whether the open window needs a new frame although nothing arrived: someone began
    /// or stopped talking, or the ping is due. Asked several times a second.
    pub fn stale(&mut self) -> bool {
        let Conn::Online(o) = &self.conn else {
            return false;
        };
        let due = self.ping_at.is_none_or(|t| t.elapsed() >= PING_EVERY);
        let live = Live {
            talking: o
                .users
                .values()
                .filter(|u| self.speaking(o, u))
                .map(|u| u.id)
                .collect(),
            ping: if due {
                o.link.conn().rtt().as_millis()
            } else {
                self.live.ping
            },
        };
        if due {
            self.ping_at = Some(Instant::now());
        }
        let changed = live != self.live;
        self.live = live;
        changed
    }

    pub fn is_online(&self) -> bool {
        self.online().is_some()
    }

    // ----- for the overlay -----

    pub fn wants_overlay(&self) -> bool {
        self.cfg.overlay != OverlayMode::Off && self.is_online()
    }

    pub fn overlay_corner(&self) -> Corner {
        self.cfg.overlay_corner
    }

    /// Whom to show; those who talk come first if not all fit.
    pub fn overlay_people(&self) -> Vec<Person> {
        let Some(o) = self.online().filter(|o| !o.afk()) else {
            return Vec::new();
        };
        let everyone = self.cfg.overlay == OverlayMode::Everyone;
        let mut people: Vec<Person> = o
            .users
            .values()
            .filter(|u| u.channel == o.my_channel())
            .map(|u| Person {
                face: o.face(u.id),
                name: u.nickname.clone(),
                talking: self.speaking(o, u),
                muted: u.muted || u.server_muted || !o.roles.can(u.role, Permission::Speak),
            })
            .filter(|p| everyone || p.talking)
            .collect();
        if people.len() > crate::overlay::MOST {
            people.sort_by_key(|p| !p.talking);
            people.truncate(crate::overlay::MOST);
        }
        people
    }

    // ----- for the tray -----

    /// Who hears nobody is not heard either. With the sound the microphone returns to what
    /// it was.
    pub fn muted(&self) -> bool {
        self.cfg.muted || self.cfg.deafened
    }

    pub fn deafened(&self) -> bool {
        self.cfg.deafened
    }

    pub fn toggle_mute(&mut self) {
        self.actions.push(Action::ToggleMute);
        self.run_actions();
    }

    pub fn toggle_deafen(&mut self) {
        self.actions.push(Action::ToggleDeafen);
        self.run_actions();
    }

    /// Hide to the tray instead of closing / minimizing (settings).
    pub fn close_to_tray(&self) -> bool {
        self.cfg.close_to_tray
    }

    pub fn minimize_to_tray(&self) -> bool {
        self.cfg.minimize_to_tray
    }

    /// One line for the tray icon tooltip.
    pub fn status_line(&self) -> String {
        let mut s = match &self.conn {
            Conn::Online(o) if o.reconnecting.is_some() => {
                tr("TeamSay: reconnecting…", "TeamSay — переподключение…").into()
            }
            Conn::Online(o) => format!("TeamSay — {}", o.server_name),
            Conn::Connecting { .. } => tr("TeamSay: connecting…", "TeamSay — подключение…").into(),
            Conn::Idle => tr("TeamSay: not connected", "TeamSay — не подключено").into(),
        };
        if self.muted() {
            s += tr(" · microphone off", " · микрофон выкл.");
        }
        if self.cfg.deafened {
            s += tr(" · sound off", " · звук выкл.");
        }
        s
    }

    /// The window is to be closed for the first time: the user is asked what that means.
    /// False when it is known.
    pub fn ask_about_closing(&mut self) -> bool {
        self.closing = !self.cfg.close_asked;
        self.closing
    }

    pub fn note_hidden(&mut self) {
        self.hidden = true;
        self.leave_lobbies();
        // Nobody would know that the microphone is still being listened to.
        if let Some(s) = &mut self.settings {
            s.check = None;
        }
        self.sync_gate();
    }

    /// How loudly somebody talks: 0 is silence, 1 is as loud as it gets.
    fn voice(&self, o: &Online, u: &User) -> f32 {
        if !self.speaking(o, u) {
            return 0.0;
        }
        let db = if u.id == o.me {
            self.shared.stats.mic_peak_db()
        } else {
            let heard = self.shared.activity.loudness(u.id);
            heard.unwrap_or(QUIET_DB)
        };
        // Also a whisper is seen.
        ((db - QUIET_DB) / (LOUD_DB - QUIET_DB)).clamp(0.2, 1.0)
    }

    fn speaking(&self, o: &Online, u: &User) -> bool {
        if o.reconnecting.is_some() {
            false
        } else if u.id == o.me {
            self.shared.stats.transmitting.load(Ordering::Relaxed)
        } else {
            u.channel == o.my_channel() && self.shared.activity.is_speaking(u.id)
        }
    }
}

/// The peaks of a whisper and of a shout, dBFS.
const QUIET_DB: f32 = -45.0;
const LOUD_DB: f32 = -1.5;

/// First four bytes of a fingerprint, enough to recognise it in the log.
fn short_fp(fp: &Fingerprint) -> String {
    fp.to_string().chars().take(11).collect()
}

fn chat_tab(target: ChatTarget) -> Tab {
    match target {
        ChatTarget::Server => Tab::Server,
        ChatTarget::Channel => Tab::Channel,
    }
}

fn request_error(request: &Request, error: RequestError) -> String {
    let what = match request {
        Request::Join { .. } | Request::Enter { .. } => {
            tr("Could not join the channel", "Не удалось перейти в канал")
        }
        Request::SetState { .. } => tr(
            "The server did not accept the microphone and sound state",
            "Сервер не принял состояние микрофона и звука",
        ),
        Request::Chat { .. } => tr("Message not sent", "Сообщение не отправлено"),
        Request::Snapshot => tr(
            "Could not update the user list",
            "Не удалось обновить список пользователей",
        ),
        Request::CreateChannel { .. } => tr("Channel not created", "Канал не создан"),
        Request::EditChannel { .. } | Request::MoveChannel { .. } => {
            tr("Channel not changed", "Канал не изменён")
        }
        Request::DeleteChannel { .. } => tr("Channel not deleted", "Канал не удалён"),
        Request::ClaimOwner { .. } => tr(
            "You did not become the owner",
            "Права владельца не получены",
        ),
        Request::SetRole { .. }
        | Request::EditRole(_)
        | Request::MoveRole { .. }
        | Request::SetDefaultRole { .. } => tr("Role not changed", "Роль не изменена"),
        Request::CreateRole(_) => tr("Role not created", "Роль не создана"),
        Request::DeleteRole { .. } => tr("Role not deleted", "Роль не удалена"),
        Request::SetServerMute { .. } => tr("Mute not changed", "Голос участника не изменён"),
        Request::Kick { .. } => tr("User not kicked", "Участник не отключён"),
        Request::Ban { .. } => tr("User not banned", "Участник не забанен"),
        Request::Unban { .. } => tr("User not unbanned", "Бан не снят"),
        Request::SetServerPassword { .. } => tr("Password not changed", "Пароль не изменён"),
        Request::ListBans { .. } => tr(
            "Could not load the bans",
            "Не удалось получить список банов",
        ),
        Request::ListAudit { .. } => {
            tr("Could not load the audit log", "Не удалось получить журнал")
        }
    };
    let RequestError::Refused(code) = error else {
        return tf!(
            "{what}: no connection to the server",
            "{what}: нет связи с сервером"; what);
    };
    let why = match code {
        ErrorCode::RateLimited => tr(
            "too many requests, try again in a second",
            "слишком много запросов, повторите через секунду",
        ),
        ErrorCode::UnknownChannel => tr("there is no such channel", "такого канала нет"),
        ErrorCode::InvalidText => tr("invalid text", "недопустимый текст"),
        ErrorCode::Forbidden => tr("you do not have the right to do this", "недостаточно прав"),
        ErrorCode::InvalidName => tr("invalid name", "недопустимое название"),
        ErrorCode::NameTaken => tr("this name is already in use", "такое название уже занято"),
        ErrorCode::LastChannel => tr("it is the last channel", "это последний канал"),
        ErrorCode::TooManyChannels => tr(
            "the server has too many channels",
            "на сервере слишком много каналов",
        ),
        ErrorCode::InvalidToken => tr(
            "the token is wrong, already used or expired",
            "токен неверный, уже использован или истёк",
        ),
        ErrorCode::ServerError => tr("internal server error", "внутренняя ошибка сервера"),
        ErrorCode::ChannelFull => tr("the channel is full", "в канале нет мест"),
        ErrorCode::WrongPassword => tr("wrong password", "неверный пароль"),
        ErrorCode::LastOpenChannel => tr(
            "one channel has to stay open to everyone",
            "хотя бы один канал должен остаться открытым для всех",
        ),
        ErrorCode::UnknownRole => tr("there is no such role", "такой роли нет"),
        ErrorCode::TooManyRoles => tr(
            "the server has too many roles",
            "на сервере слишком много ролей",
        ),
        ErrorCode::DefaultRole => tr("newcomers get this role", "эту роль получают новички"),
        ErrorCode::UnknownUser => tr("this user is not online", "такого участника нет в сети"),
    };
    format!("{what}: {why}")
}

fn password_needed(e: &anyhow::Error) -> bool {
    use teamsay_protocol::control::RefuseReason;
    use teamsay_transport::TransportError;
    matches!(
        e.downcast_ref(),
        Some(TransportError::Refused(RefuseReason::PasswordNeeded))
    )
}

fn connect_error(e: &anyhow::Error) -> String {
    use teamsay_protocol::control::RefuseReason as R;
    use teamsay_transport::TransportError as T;
    if e.is::<Replaced>() {
        return tr(
            "you connected to this server from another client",
            "вы подключились к этому серверу с другого клиента",
        )
        .into();
    }
    if e.is::<NoLobby>() {
        return tr("this lobby is closed", "это лобби закрыто").into();
    }
    if let Some(r) = e.downcast_ref::<Removed>() {
        let what = if r.banned {
            tr("you were banned", "вас забанили")
        } else {
            tr("a moderator kicked you", "вас выгнал модератор")
        };
        return if r.reason.is_empty() {
            what.into()
        } else {
            tf!("{what}, reason: {}", "{what}, причина: {}", r.reason; what)
        };
    }
    match e.downcast_ref::<T>() {
        Some(T::Refused(R::Banned { until: 0 })) => tr(
            "you are banned on this server",
            "вы забанены на этом сервере",
        )
        .into(),
        Some(T::Refused(R::Banned { until })) => {
            tf!(
                "you are banned on this server, {} left",
                "вы забанены на этом сервере, осталось {}",
                time_left(*until)
            )
        }
        Some(T::Refused(R::NicknameTaken)) => {
            tr("this nickname is taken", "этот ник уже занят").into()
        }
        Some(T::Refused(R::NicknameInvalid)) => tr("invalid nickname", "недопустимый ник").into(),
        Some(T::Refused(R::ServerFull)) => tr("the server is full", "сервер заполнен").into(),
        Some(T::Refused(R::VersionMismatch)) => tr(
            "the client's version does not match the server",
            "версия клиента не подходит к серверу",
        )
        .into(),
        Some(T::Refused(R::AuthFailed)) => tr(
            "the server did not accept the user key",
            "сервер не принял ключ пользователя",
        )
        .into(),
        Some(T::Refused(R::ServerError)) => tr(
            "internal server error, try again later",
            "внутренняя ошибка сервера, попробуйте позже",
        )
        .into(),
        Some(T::Refused(_)) => tr(
            "the server refused the connection",
            "сервер отклонил подключение",
        )
        .into(),
        Some(T::HandshakeTimeout) => tr("the server does not respond", "сервер не отвечает").into(),
        Some(T::Connection(_)) => tr(
            "no connection: check the address and the port (UDP)",
            "нет соединения: проверьте адрес и порт (UDP)",
        )
        .into(),
        _ => format!("{e:#}"),
    }
}

fn role_name(roles: &Roles, r: RoleId) -> &str {
    match r {
        RoleId::OWNER => tr("Owner", "Владелец"),
        r => role_text(roles.name(r)),
    }
}

/// The roles a server starts with are called in the user's language until renamed.
fn role_text(name: &str) -> &str {
    match name {
        "Administrator" => tr("Administrator", "Администратор"),
        "Moderator" => tr("Moderator", "Модератор"),
        "Member" => tr("Member", "Участник"),
        name => name,
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::view::duration;
    use super::*;

    #[test]
    fn durations_use_the_largest_whole_unit() {
        let got = [0, 59, 60, 3599, 3600, 86_399, 86_400, 30 * 86_400].map(duration);
        let want = [
            "1 min", "1 min", "1 min", "59 min", "1 h", "23 h", "1 d", "30 d",
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn pages_are_appended_and_the_first_one_starts_anew() {
        let mut p = Pages::default();
        p.add(0, vec![1; PAGE_SIZE]);
        assert!(p.more);
        p.add(7, vec![2]);
        assert_eq!(
            (p.items.as_ref().unwrap().len(), p.more),
            (PAGE_SIZE + 1, false)
        );
        p.add(0, vec![3]);
        assert_eq!(p.items, Some(vec![3]));
    }
}
