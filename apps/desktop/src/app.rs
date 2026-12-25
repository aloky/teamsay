//! Main window: TeamSpeak-like layout (menu, toolbar, server tree, info panel,
//! chat/log, status bar) in the novo-auto visual style (`docs/design.md`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use egui::{
    self, Align, Button, CentralPanel, ComboBox, Frame, Key, Layout, Margin, Modal, Panel,
    RichText, ScrollArea, TextEdit, Ui,
};
use egui_phosphor::fill as icon;
use teamsay_protocol::control::{
    Channel, ChatTarget, ErrorCode, LeaveCause, MAX_CHANNEL_NAME_CHARS, OwnerToken, Request,
    StateEvent, User, validate_chat, validate_name, validate_nickname,
};
use teamsay_protocol::moderation::{
    AuditAction, AuditEntry, Ban, PAGE_SIZE, Permission, Role, validate_reason,
};
use teamsay_session::audio::{Audio, AudioSettings, Shared};
use teamsay_session::link::{Event, Link, Removed, Replaced, RequestError, Wake, server_key};
use teamsay_session::ptt::PttKey;
use teamsay_transport::{Fingerprint, Trust};

use crate::config::{Bookmark, Config, DEFAULT_PTT};
use crate::known::KnownServers;
use crate::lang::{self, Lang, tf, tr};
use crate::theme::{bold, c, regular, semibold, size};
use crate::widgets::{self, glyph, secondary, title};

/// Keys offered for push-to-talk (any `device_query` key name also works in the file).
#[cfg(not(target_os = "macos"))]
const PTT_KEYS: [&str; 12] = [
    "CapsLock", "LAlt", "RAlt", "LControl", "RControl", "LShift", "Grave", "V", "B", "F13",
    "Mouse4", "Mouse5",
];
#[cfg(target_os = "macos")]
const PTT_KEYS: [&str; 10] = [
    "ROption", "LOption", "RCommand", "LControl", "RControl", "LShift", "Grave", "V", "B", "F13",
];
const MAX_LOG: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selected {
    Server,
    Channel(u32),
    User(u32),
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
    from: Option<String>,
    text: String,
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
    channels: Vec<Channel>,
    users: BTreeMap<u32, User>,
}

impl Online {
    /// The role whose rights to offer in the interface; the server checks again.
    fn role(&self) -> Role {
        match self.users.get(&self.me) {
            Some(u) if self.reconnecting.is_none() => u.role,
            _ => Role::Member,
        }
    }

    fn can(&self, p: Permission) -> bool {
        self.role().can(p)
    }

    fn server_muted(&self) -> bool {
        self.users.get(&self.me).is_some_and(|u| u.server_muted)
    }

    fn my_channel(&self) -> u32 {
        self.users.get(&self.me).map_or(0, |u| u.channel)
    }

    fn channel_name(&self, id: u32) -> &str {
        self.channels
            .iter()
            .find(|c| c.id == id)
            .map_or("?", |c| c.name.as_str())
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
        first_use: bool,
        result: Receiver<anyhow::Result<Link>>,
    },
    Online(Box<Online>),
}

#[derive(Default)]
struct ConnectForm {
    open: bool,
    address: String,
    fingerprint: String,
    nickname: String,
    save: bool,
    name: String,
    error: Option<String>,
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

struct SettingsForm {
    draft: Config,
    inputs: Vec<String>,
    outputs: Vec<String>,
}

/// A window about one administrative action.
#[derive(Clone)]
enum AdminDialog {
    Create {
        name: String,
    },
    Rename {
        channel: u32,
        name: String,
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
    Disconnect,
    Quit,
    AddBookmark,
    ToggleMute,
    ToggleDeafen,
    OpenSettings,
    Join(u32),
    Select(Selected),
    SendChat,
    OpenAdmin(AdminDialog),
    /// To the server as is.
    Ask(Request),
    OpenBans,
    OpenAudit,
}

pub struct App {
    rt: tokio::runtime::Runtime,
    /// Wakes the event loop (and repaints the window, if any) after network events.
    wake: Wake,
    /// Window title wanted by the app; the shell applies it.
    pub title: String,
    /// Set when the user chose "Выход".
    pub quit: bool,
    cfg: Config,
    shared: Shared,
    conn: Conn,
    selected: Selected,
    tab: Tab,
    chat_input: String,
    log: Vec<Line>,
    connect: ConnectForm,
    settings: Option<SettingsForm>,
    actions: Vec<Action>,
    /// Loaded on the first connect.
    identity: Option<crate::identity::Identity>,
    known: KnownServers,
    cert_changed: Option<CertChanged>,
    admin_dialog: Option<AdminDialog>,
    list_window: Option<ListWindow>,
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
        shared.gate.muted.store(cfg.muted, Ordering::Relaxed);
        shared
            .control
            .set_gain(if cfg.deafened { 0.0 } else { 1.0 });
        Self {
            rt,
            wake,
            title: "TeamSay".into(),
            quit: false,
            cfg,
            shared,
            conn: Conn::Idle,
            selected: Selected::Server,
            tab: Tab::Server,
            chat_input: String::new(),
            log: Vec::new(),
            connect: ConnectForm::default(),
            settings: None,
            actions: Vec::new(),
            identity: None,
            known,
            cert_changed: None,
            admin_dialog: None,
            list_window: None,
        }
    }

    /// See [`crate::single::claim`]; uses the app's runtime.
    pub fn claim_single_instance(&self, on_open: impl Fn() + Send + Sync + 'static) -> bool {
        crate::single::claim(&self.rt, on_open)
    }

    /// Connects as soon as the window is up (command line `--connect`).
    pub fn connect_on_start(&mut self, b: Bookmark, nick: Option<String>) {
        if let Some(n) = nick {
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
            ..AudioSettings::default()
        }
    }

    fn online(&self) -> Option<&Online> {
        match &self.conn {
            Conn::Online(o) => Some(o),
            _ => None,
        }
    }

    fn push(&mut self, tab: Tab, kind: Kind, from: Option<String>, text: String) {
        self.log.push(Line {
            tab,
            kind,
            from,
            text,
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
                "Не удалось сохранить настройки: {e}"
            ));
        }
    }

    // ----- connection -----

    fn start_connect(&mut self, b: Bookmark) {
        // A fingerprint given by hand pins; otherwise the one remembered from the
        // first connection; otherwise this is the first connection (ADR-0010).
        let key = server_key(&b.address);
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
        self.connect.fingerprint = b.fingerprint.clone();
        if self.identity.is_none() {
            let id = crate::identity::load_or_create();
            if let Some(p) = &id.problem {
                self.error(tf!(
                    "Your user key is not saved in the system's credential store ({p}). Servers will see you as a new user after every start.", "Ключ пользователя не сохранён в системном хранилище ({p}). \
                     Серверы увидят вас как нового пользователя при каждом запуске."
                ));
            }
            self.identity = Some(id);
        }
        let key = Arc::clone(&self.identity.as_ref().expect("loaded above").key);
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = Arc::clone(&self.wake);
        let done = Arc::clone(&self.wake);
        let stats = Arc::clone(&self.shared.stats);
        let address = b.address.trim().to_owned();
        let addr = address.clone();
        self.rt.spawn(async move {
            let r = Link::connect(&addr, trust, &nickname, key, stats, wake).await;
            let _ = tx.send(r);
            done();
        });
        self.info(tf!("Connecting to {address}…", "Подключение к {address}…"));
        self.conn = Conn::Connecting {
            address,
            bookmark: b,
            first_use: trust == Trust::FirstUse,
            result: rx,
        };
    }

    fn on_connected(&mut self, mut link: Link, address: String, bookmark: Bookmark) {
        let w = link.welcome.clone();
        let users = w.users.iter().map(|u| (u.id, u.clone())).collect();
        let mut audio = None;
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
                    self.error(tf!(
                        "Audio did not start: {e:#}. Check the devices in the settings.",
                        "Звук не запущен: {e:#}. Проверьте устройства в настройках."
                    ));
                }
            }
        }
        if self.cfg.muted || self.cfg.deafened {
            link.send(Request::SetState {
                muted: self.cfg.muted,
                deafened: self.cfg.deafened,
            });
        }
        self.info(tf!("Connected to “{}”", "Подключено к «{}»", w.server_name));
        self.title = format!("{} — TeamSay", w.server_name);
        self.selected = Selected::Server;
        self.conn = Conn::Online(Box::new(Online {
            link,
            audio,
            address,
            bookmark,
            reconnecting: None,
            me: w.user_id,
            server_name: w.server_name,
            channels: w.channels,
            users,
        }));
        self.sync_gate();
    }

    fn disconnect(&mut self, log: bool) {
        self.admin_dialog = None;
        self.list_window = None;
        let was = std::mem::replace(&mut self.conn, Conn::Idle);
        if let Conn::Online(o) = was {
            let o = *o;
            if let Some(a) = o.audio {
                a.stop();
            }
            o.link.disconnect();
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
        let settings = self.audio_settings();
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        let rx = match o.audio.take() {
            Some(a) => a.stop(),
            None => match o.link.incoming.take() {
                Some(rx) => rx,
                None => return,
            },
        };
        match Audio::start(&settings, o.link.outgoing.clone(), rx, &self.shared) {
            Ok(a) => {
                let msg = tf!(
                    "Audio: {} → {}",
                    "Звук: {} → {}",
                    a.input_name,
                    a.output_name
                );
                o.audio = Some(a);
                self.info(msg);
            }
            Err((e, rx)) => {
                o.link.incoming = Some(rx);
                self.error(tf!("Audio did not start: {e:#}", "Звук не запущен: {e:#}"));
            }
        }
    }

    /// Opens or closes the microphone: the user's own choice or a moderator's. The
    /// server drops the voice of a muted user anyway.
    fn sync_gate(&self) {
        let muted = self.cfg.muted || self.online().is_some_and(Online::server_muted);
        self.shared.gate.muted.store(muted, Ordering::Relaxed);
    }

    fn send_state(&self) {
        if let Some(o) = self.online() {
            o.link.send(Request::SetState {
                muted: self.cfg.muted,
                deafened: self.cfg.deafened,
            });
        }
    }

    /// Applies results and events that arrived since the last call. Called before
    /// each frame and, while the window is closed, whenever the network wakes us.
    pub fn poll(&mut self) {
        if let Conn::Connecting {
            result,
            address,
            bookmark,
            first_use,
        } = &self.conn
        {
            match result.try_recv() {
                Ok(Ok(link)) => {
                    let (address, first_use) = (address.clone(), *first_use);
                    let bookmark = bookmark.clone();
                    let key = server_key(&address);
                    if self.known.get(&key) != Some(link.fingerprint) {
                        if let Err(e) = self.known.remember(&key, link.fingerprint) {
                            self.error(tf!(
                                "Could not save the server's fingerprint: {e}",
                                "Не удалось сохранить отпечаток сервера: {e}"
                            ));
                        }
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
                    let msg = connect_error(&e);
                    self.conn = Conn::Idle;
                    self.error(tf!(
                        "Could not connect: {msg}",
                        "Не удалось подключиться: {msg}"
                    ));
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
                Event::State(e) => self.apply(e),
                Event::Snapshot(s) => {
                    self.replace_state(s.channels, s.users);
                }
                Event::Chat { from, target, text } => {
                    let Some(nick) = self.online().map(|o| o.nick(from)) else {
                        continue;
                    };
                    self.push(chat_tab(target), Kind::Chat, Some(nick), text);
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
                                "Соединение потеряно ({reason}), переподключение…"
                            ));
                        }
                    }
                }
                Event::Reconnected(w) => {
                    if let Conn::Online(o) = &mut self.conn {
                        o.reconnecting = None;
                        o.me = w.user_id;
                        o.server_name = w.server_name;
                    }
                    self.replace_state(w.channels, w.users);
                    self.info(tr("Connection restored", "Соединение восстановлено").into());
                }
                Event::Closed(e) => {
                    let changed = self
                        .online()
                        .and_then(|o| CertChanged::from_error(&e, &o.bookmark));
                    self.disconnect(false);
                    match changed {
                        Some(ch) => self.certificate_changed(ch),
                        None => self.error(tf!(
                            "Connection closed: {}",
                            "Соединение закрыто: {}",
                            connect_error(&e)
                        )),
                    }
                }
            }
        }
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
    fn replace_state(&mut self, channels: Vec<Channel>, users: Vec<User>) {
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        o.channels = channels;
        o.users = users.into_iter().map(|u| (u.id, u)).collect();
        let gone = match self.selected {
            Selected::Server => false,
            Selected::Channel(id) => !o.channels.iter().any(|c| c.id == id),
            Selected::User(id) => !o.users.contains_key(&id),
        };
        if gone {
            self.selected = Selected::Server;
        }
        self.sync_gate();
    }

    fn apply(&mut self, e: StateEvent) {
        let Conn::Online(o) = &mut self.conn else {
            return;
        };
        let text = match e {
            StateEvent::ChannelCreated(c) => {
                let t = tf!("Channel “{}” created", "Создан канал «{}»", c.name);
                o.channels.push(c);
                t
            }
            StateEvent::ChannelRenamed { channel, name } => {
                let t = tf!(
                    "Channel “{}” is now “{name}”",
                    "Канал «{}» теперь «{name}»",
                    o.channel_name(channel)
                );
                if let Some(c) = o.channels.iter_mut().find(|c| c.id == channel) {
                    c.name = name;
                }
                t
            }
            StateEvent::ChannelDeleted { channel } => {
                let t = tf!(
                    "Channel “{}” deleted",
                    "Канал «{}» удалён",
                    o.channel_name(channel)
                );
                o.channels.retain(|c| c.id != channel);
                if self.selected == Selected::Channel(channel) {
                    self.selected = Selected::Server;
                }
                t
            }
            StateEvent::UserRole { user, role } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.role = role;
                }
                if user == o.me {
                    tf!(
                        "Your role is now: {}",
                        "Ваша роль теперь: {}",
                        role_name(role)
                    )
                } else {
                    tf!(
                        "{}: new role, {}",
                        "{}: новая роль — {}",
                        o.nick(user),
                        role_name(role)
                    )
                }
            }
            StateEvent::UserServerMuted { user, muted } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.server_muted = muted;
                }
                match (user == o.me, muted) {
                    (true, true) => tr(
                        "A moderator muted you: nobody hears you",
                        "Модератор заглушил вас: вас никто не слышит",
                    )
                    .into(),
                    (true, false) => {
                        tr("A moderator unmuted you", "Модератор вернул вам голос").into()
                    }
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
            StateEvent::UserJoined(u) => {
                let t = tf!("{} connected", "{} подключился", u.nickname);
                o.users.insert(u.id, u);
                t
            }
            StateEvent::UserLeft { user, cause } => {
                let what = match cause {
                    LeaveCause::Left => tr("disconnected", "отключился"),
                    LeaveCause::Kicked => tr("was kicked by a moderator", "отключён модератором"),
                    LeaveCause::Banned => tr("was banned", "забанен"),
                };
                let t = format!("{} {what}", o.nick(user));
                o.users.remove(&user);
                if self.selected == Selected::User(user) {
                    self.selected = Selected::Server;
                }
                t
            }
            StateEvent::UserMoved { user, channel } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.channel = channel;
                }
                let ch = o.channel_name(channel).to_owned();
                if user == o.me {
                    tf!("You joined “{ch}”", "Вы перешли в «{ch}»")
                } else {
                    tf!("{} joined “{ch}”", "{} перешёл в «{ch}»", o.nick(user))
                }
            }
            StateEvent::UserState {
                user,
                muted,
                deafened,
            } => {
                if let Some(u) = o.users.get_mut(&user) {
                    u.muted = muted;
                    u.deafened = deafened;
                }
                return;
            }
        };
        self.sync_gate();
        self.info(text);
    }

    fn run_actions(&mut self) {
        for a in std::mem::take(&mut self.actions) {
            match a {
                Action::OpenConnect => {
                    if self.connect.nickname.is_empty() {
                        self.connect.nickname = self.cfg.nickname.clone();
                    }
                    self.connect.error = None;
                    self.connect.open = true;
                }
                Action::Connect(b) => self.start_connect(b),
                Action::Disconnect => self.disconnect(true),
                Action::Quit => self.quit = true,
                Action::AddBookmark => {
                    if let Some(b) = self.current_bookmark()
                        && !self.cfg.bookmarks.iter().any(|x| x.address == b.address)
                    {
                        self.info(tf!(
                            "Bookmark “{}” added",
                            "Закладка «{}» добавлена",
                            b.name
                        ));
                        self.cfg.bookmarks.push(b);
                        self.save_config();
                    }
                }
                Action::ToggleMute => {
                    self.cfg.muted = !self.cfg.muted;
                    self.sync_gate();
                    self.send_state();
                    self.save_config();
                }
                Action::ToggleDeafen => {
                    self.cfg.deafened = !self.cfg.deafened;
                    self.shared
                        .control
                        .set_gain(if self.cfg.deafened { 0.0 } else { 1.0 });
                    self.send_state();
                    self.save_config();
                }
                Action::OpenSettings => {
                    let names = |v: Vec<teamsay_audio::devices::DeviceInfo>| {
                        v.into_iter().map(|d| d.name).collect()
                    };
                    self.settings = Some(SettingsForm {
                        draft: self.cfg.clone(),
                        inputs: names(teamsay_audio::devices::list_inputs()),
                        outputs: names(teamsay_audio::devices::list_outputs()),
                    });
                }
                Action::Join(ch) => {
                    if let Some(o) = self.online()
                        && o.my_channel() != ch
                    {
                        o.link.send(Request::Join { channel: ch });
                    }
                }
                Action::Select(s) => self.selected = s,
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
                        o.link.send(Request::Chat { target, text });
                        self.chat_input.clear();
                    }
                }
            }
        }
    }

    fn current_bookmark(&self) -> Option<Bookmark> {
        let o = self.online()?;
        let fingerprint = self
            .cfg
            .bookmarks
            .iter()
            .find(|b| b.address == o.address)
            .map_or_else(
                || self.connect.fingerprint.clone(),
                |b| b.fingerprint.clone(),
            );
        Some(Bookmark {
            name: o.server_name.clone(),
            address: o.address.clone(),
            fingerprint,
        })
    }

    // ----- for the tray -----

    pub fn muted(&self) -> bool {
        self.cfg.muted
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
        if self.cfg.muted {
            s += tr(" · microphone off", " · микрофон выкл.");
        }
        if self.cfg.deafened {
            s += tr(" · sound off", " · звук выкл.");
        }
        s
    }

    pub fn note_hidden(&mut self) {
        self.info(
            tr(
                "Window closed, TeamSay keeps running in the tray",
                "Окно закрыто, TeamSay работает в трее",
            )
            .into(),
        );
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
        Request::Join { .. } => tr("Could not join the channel", "Не удалось перейти в канал"),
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
        Request::RenameChannel { .. } => tr("Channel not renamed", "Канал не переименован"),
        Request::DeleteChannel { .. } => tr("Channel not deleted", "Канал не удалён"),
        Request::ClaimOwner { .. } => tr(
            "You did not become the owner",
            "Права владельца не получены",
        ),
        Request::SetRole { .. } => tr("Role not changed", "Роль не изменена"),
        Request::SetServerMute { .. } => tr("Mute not changed", "Голос участника не изменён"),
        Request::Kick { .. } => tr("User not kicked", "Участник не отключён"),
        Request::Ban { .. } => tr("User not banned", "Участник не забанен"),
        Request::Unban { .. } => tr("User not unbanned", "Бан не снят"),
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
            "{what}: нет связи с сервером"
        );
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
        ErrorCode::NameTaken => tr(
            "a channel with this name already exists",
            "канал с таким названием уже есть",
        ),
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
        ErrorCode::UnknownUser => tr("this user is not online", "такого участника нет в сети"),
    };
    format!("{what}: {why}")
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
    if let Some(r) = e.downcast_ref::<Removed>() {
        let what = if r.banned {
            tr("you were banned", "вас забанили")
        } else {
            tr("a moderator kicked you", "вас отключил модератор")
        };
        return if r.reason.is_empty() {
            what.into()
        } else {
            tf!("{what}, reason: {}", "{what}, причина: {}", r.reason)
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

// ----- drawing -----

impl App {
    /// Draws one frame into the window's root `Ui`.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.poll();
        if self.online().is_some() {
            // Speaking indicators and ping.
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        self.menu_bar(ui);
        self.toolbar(ui);
        self.status_bar(ui);
        self.chat_panel(ui);
        self.info_panel(ui);
        CentralPanel::no_frame()
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: size::PAGE as i8,
                right: 6,
                top: 0,
                bottom: 6,
            }))
            .show(ui, |ui| self.tree(ui));
        let root = ui.scope_id();
        self.connect_dialog(ui.ctx(), root);
        self.settings_dialog(ui.ctx(), root);
        self.cert_changed_dialog(ui.ctx(), root);
        self.list_dialog(ui.ctx(), root);
        self.admin_dialog(ui.ctx(), root);
        self.run_actions();
    }
}

impl App {
    fn menu_bar(&mut self, ui: &mut Ui) {
        let online = self.online().is_some();
        let bookmarks = self.cfg.bookmarks.clone();
        let can_claim = self
            .online()
            .is_some_and(|o| o.reconnecting.is_none() && o.role() != Role::Owner);
        let (muted, deafened) = (self.cfg.muted, self.cfg.deafened);
        let mut act = Vec::new();
        Panel::top("menu")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(c::BG)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button(tr("Connections", "Подключения"), |ui| {
                        if ui.button(tr("Connect…", "Подключиться…")).clicked() {
                            act.push(Action::OpenConnect);
                        }
                        if ui
                            .add_enabled(online, Button::new(tr("Disconnect", "Отключиться")))
                            .clicked()
                        {
                            act.push(Action::Disconnect);
                        }
                        ui.separator();
                        if ui.button(tr("Quit", "Выход")).clicked() {
                            act.push(Action::Quit);
                        }
                    });
                    ui.menu_button(tr("Bookmarks", "Закладки"), |ui| {
                        for b in &bookmarks {
                            if ui.button(&b.name).clicked() {
                                act.push(Action::Connect(b.clone()));
                            }
                        }
                        if !bookmarks.is_empty() {
                            ui.separator();
                        }
                        if ui
                            .add_enabled(
                                online,
                                Button::new(tr("Add this server", "Добавить текущий сервер")),
                            )
                            .clicked()
                        {
                            act.push(Action::AddBookmark);
                        }
                    });
                    ui.menu_button(tr("Me", "Я"), |ui| {
                        let m = if muted {
                            tr("Unmute microphone", "Включить микрофон")
                        } else {
                            tr("Mute microphone", "Выключить микрофон")
                        };
                        if ui.button(m).clicked() {
                            act.push(Action::ToggleMute);
                        }
                        let d = if deafened {
                            tr("Turn sound on", "Включить звук")
                        } else {
                            tr("Turn sound off", "Выключить звук")
                        };
                        if ui.button(d).clicked() {
                            act.push(Action::ToggleDeafen);
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_claim,
                                Button::new(tr("Become owner…", "Стать владельцем…")),
                            )
                            .clicked()
                        {
                            act.push(Action::OpenAdmin(AdminDialog::Claim {
                                token: String::new(),
                            }));
                        }
                    });
                    ui.menu_button(tr("Settings", "Настройки"), |ui| {
                        if ui
                            .button(tr(
                                "Audio, push-to-talk, language…",
                                "Звук, push-to-talk, трей…",
                            ))
                            .clicked()
                        {
                            act.push(Action::OpenSettings);
                        }
                    });
                    ui.menu_button(tr("Help", "Справка"), |ui| {
                        ui.label(format!("TeamSay {}", env!("CARGO_PKG_VERSION")));
                        ui.label(secondary(tr("Protocol teamsay/1", "Протокол teamsay/1")));
                    });
                });
            });
        self.actions.extend(act);
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let online = self.online().is_some();
        let connecting = matches!(self.conn, Conn::Connecting { .. });
        let (muted, deafened) = (self.cfg.muted, self.cfg.deafened);
        let status = match &self.conn {
            Conn::Online(o) if o.reconnecting.is_some() => (
                c::ORANGE,
                tf!("{} · reconnecting…", "{} · переподключение…", o.server_name),
            ),
            Conn::Online(o) => (
                c::GREEN,
                tf!(
                    "{} · {} ms",
                    "{} · {} мс",
                    o.server_name,
                    o.link.conn().rtt().as_millis()
                ),
            ),
            Conn::Connecting { address, .. } => (
                c::ORANGE,
                tf!("Connecting to {address}…", "Подключение к {address}…"),
            ),
            Conn::Idle => (c::GREY, tr("Not connected", "Не подключено").to_owned()),
        };
        let mut act = Vec::new();
        Panel::top("toolbar")
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: size::PAGE as i8,
                right: size::PAGE as i8,
                top: 2,
                bottom: 10,
            }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let d = size::ROUND_BUTTON + 4.0;
                    if online {
                        if widgets::tool_button(ui, icon::SIGN_OUT, d, false, true)
                            .on_hover_text(tr("Disconnect", "Отключиться"))
                            .clicked()
                        {
                            act.push(Action::Disconnect);
                        }
                    } else if widgets::tool_button(ui, icon::PLUGS_CONNECTED, d, false, !connecting)
                        .on_hover_text(tr("Connect", "Подключиться"))
                        .clicked()
                    {
                        act.push(Action::OpenConnect);
                    }
                    ui.add_space(6.0);
                    let mic = if muted {
                        icon::MICROPHONE_SLASH
                    } else {
                        icon::MICROPHONE
                    };
                    let tip = if muted {
                        tr("Unmute microphone", "Включить микрофон")
                    } else {
                        tr("Mute microphone", "Выключить микрофон")
                    };
                    if widgets::tool_button(ui, mic, d, muted, true)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        act.push(Action::ToggleMute);
                    }
                    let spk = if deafened {
                        icon::SPEAKER_SLASH
                    } else {
                        icon::HEADPHONES
                    };
                    let tip = if deafened {
                        tr("Turn sound on", "Включить звук")
                    } else {
                        tr("Turn sound off", "Выключить звук")
                    };
                    if widgets::tool_button(ui, spk, d, deafened, true)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        act.push(Action::ToggleDeafen);
                    }
                    ui.add_space(6.0);
                    if widgets::tool_button(ui, icon::BOOKMARK_SIMPLE, d, false, online)
                        .on_hover_text(tr("Add to bookmarks", "Добавить в закладки"))
                        .clicked()
                    {
                        act.push(Action::AddBookmark);
                    }
                    if widgets::tool_button(ui, icon::GEAR_SIX, d, false, true)
                        .on_hover_text(tr("Settings", "Настройки"))
                        .clicked()
                    {
                        act.push(Action::OpenSettings);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        widgets::pill(ui, icon::CIRCLE, status.0, &status.1);
                    });
                });
            });
        self.actions.extend(act);
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let transmitting = self.shared.stats.transmitting.load(Ordering::Relaxed);
        let lost = self.online().and_then(|o| o.reconnecting);
        let net = self.online().map(|o| {
            let s = o.link.conn().stats();
            let loss = if s.path.sent_packets > 0 {
                s.path.lost_packets as f64 * 100.0 / s.path.sent_packets as f64
            } else {
                0.0
            };
            tf!(
                "Ping {} ms · loss {:.1}% · {} online",
                "Пинг {} мс · потери {:.1} % · {} в сети",
                o.link.conn().rtt().as_millis(),
                loss,
                o.users.len()
            )
        });
        let audio_ok = self.online().is_none_or(|o| o.audio.is_some());
        let ptt = self.cfg.ptt.clone();
        let muted = self.cfg.muted;
        let server_muted = self.online().is_some_and(Online::server_muted);
        Panel::bottom("status")
            .resizable(false)
            .exact_size(30.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(c::NAV)
                    .inner_margin(Margin::symmetric(size::PAGE as i8, 5)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    match &net {
                        Some(_) if lost.is_some() => {
                            ui.label(glyph(icon::WIFI_SLASH, 14.0, c::ORANGE));
                            ui.label(secondary(&tf!(
                                "No connection to the server, attempt {}",
                                "Нет связи с сервером, попытка {}",
                                lost.unwrap_or_default()
                            )));
                        }
                        Some(t) => {
                            ui.label(glyph(icon::WIFI_HIGH, 14.0, c::GREEN));
                            ui.label(secondary(t));
                        }
                        None => {
                            ui.label(secondary(tr("No connection", "Нет подключения")));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (g, color, text) = if !audio_ok {
                            (
                                icon::WARNING,
                                c::ORANGE,
                                tr("Audio is not running", "Звук не запущен").to_owned(),
                            )
                        } else if server_muted {
                            (
                                icon::PROHIBIT,
                                c::RED,
                                tr("Muted by a moderator", "Вас заглушил модератор").to_owned(),
                            )
                        } else if muted {
                            (
                                icon::MICROPHONE_SLASH,
                                c::RED,
                                tr("Microphone off", "Микрофон выключен").to_owned(),
                            )
                        } else if lost.is_some() {
                            (
                                icon::WARNING,
                                c::ORANGE,
                                tr("Voice is not sent", "Голос не передаётся").to_owned(),
                            )
                        } else if transmitting {
                            (
                                icon::MICROPHONE,
                                c::ACCENT,
                                tr("Talking", "Передача").to_owned(),
                            )
                        } else if ptt.is_empty() {
                            (
                                icon::MICROPHONE,
                                c::TEXT_SECONDARY,
                                tr("Open microphone", "Открытый микрофон").to_owned(),
                            )
                        } else {
                            (
                                icon::MICROPHONE,
                                c::TEXT_SECONDARY,
                                tf!("Hold {ptt}", "Удерживайте {ptt}"),
                            )
                        };
                        ui.label(RichText::new(text).font(semibold(13.0)).color(color));
                        ui.label(glyph(g, 14.0, color));
                    });
                });
            });
    }

    fn chat_panel(&mut self, ui: &mut Ui) {
        let online = self.online().is_some_and(|o| o.reconnecting.is_none());
        let channel_name = self
            .online()
            .map(|o| o.channel_name(o.my_channel()).to_owned());
        let mut act = Vec::new();
        Panel::bottom("chat")
            .resizable(true)
            .default_size(220.0)
            .min_size(140.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: size::PAGE as i8,
                right: size::PAGE as i8,
                top: 6,
                bottom: 10,
            }))
            .show(ui, |ui| {
                Frame::new()
                    .fill(c::SECTION)
                    .corner_radius(size::SECTION_RADIUS)
                    .inner_margin(Margin::same(size::SECTION_PAD))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(ui.available_height());
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            ui.label(glyph(icon::CHAT_CIRCLE_TEXT, 18.0, c::BLUE));
                            ui.label(
                                RichText::new(tr("Chat", "Чат"))
                                    .font(semibold(16.0))
                                    .color(c::TEXT_STRONG),
                            );
                            ui.add_space(8.0);
                            if widgets::tab(ui, tr("Server", "Сервер"), self.tab == Tab::Server)
                                .clicked()
                            {
                                self.tab = Tab::Server;
                            }
                            let ch = channel_name.as_deref().unwrap_or(tr("Channel", "Канал"));
                            if widgets::tab(ui, ch, self.tab == Tab::Channel).clicked() {
                                self.tab = Tab::Channel;
                            }
                        });
                        ui.add_space(6.0);
                        let input_h = 42.0;
                        ScrollArea::vertical()
                            .auto_shrink(false)
                            .stick_to_bottom(true)
                            .max_height((ui.available_height() - input_h).max(20.0))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                // Text rows, not widget rows: no 32 px minimum height.
                                ui.spacing_mut().interact_size.y = 18.0;
                                for line in self.log.iter().filter(|l| l.tab == self.tab) {
                                    log_line(ui, line);
                                }
                            });
                        ui.horizontal(|ui| {
                            let hint = match self.tab {
                                Tab::Server => {
                                    tr("Message to the whole server", "Сообщение всему серверу")
                                }
                                Tab::Channel => tr("Message to the channel", "Сообщение в канал"),
                            };
                            let edit = ui.add_enabled(
                                online,
                                TextEdit::singleline(&mut self.chat_input)
                                    .hint_text(hint)
                                    .char_limit(teamsay_protocol::control::MAX_CHAT_CHARS)
                                    .margin(Margin::symmetric(14, 8))
                                    .desired_width(ui.available_width() - 44.0),
                            );
                            let enter =
                                edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            let send = widgets::tool_button(
                                ui,
                                icon::PAPER_PLANE_RIGHT,
                                34.0,
                                false,
                                online,
                            )
                            .on_hover_text(tr("Send", "Отправить"));
                            if enter || send.clicked() {
                                act.push(Action::SendChat);
                                edit.request_focus();
                            }
                        });
                    });
            });
        self.actions.extend(act);
    }

    fn info_panel(&mut self, ui: &mut Ui) {
        let mut act = Vec::new();
        Panel::right("info")
            .resizable(true)
            .default_size(300.0)
            .min_size(240.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(c::BG).inner_margin(Margin {
                left: 6,
                right: size::PAGE as i8,
                top: 0,
                bottom: 6,
            }))
            .show(ui, |ui| {
                Frame::new()
                    .fill(c::SECTION)
                    .corner_radius(size::SECTION_RADIUS)
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                            match self.online() {
                                None => self.info_offline(ui),
                                Some(o) => self.info_online(ui, o, &mut act),
                            }
                        });
                    });
            });
        self.actions.extend(act);
    }

    fn info_offline(&self, ui: &mut Ui) {
        ui.label(
            RichText::new("TeamSay")
                .font(bold(22.0))
                .color(c::TEXT_STRONG),
        );
        ui.add_space(4.0);
        ui.label(secondary(tr(
            "Voice chat for your team. The server's owner gives you its address.",
            "Голосовой чат для своей команды. Адрес сервера даёт его владелец.",
        )));
        ui.add_space(12.0);
        let nick = if self.cfg.nickname.is_empty() {
            tr("not set", "не задан")
        } else {
            &self.cfg.nickname
        };
        kv(ui, tr("Nickname", "Ник"), nick);
        let mode = if self.cfg.ptt.is_empty() {
            tr("open microphone", "открытый микрофон").to_owned()
        } else {
            format!("push-to-talk, {}", self.cfg.ptt)
        };
        kv(ui, tr("Mode", "Режим"), &mode);
    }

    fn info_online(&self, ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        match self.selected {
            Selected::Server => {
                widgets::icon_circle(ui, icon::HARD_DRIVES, c::ACCENT, c::ACCENT_CIRCLE, 44.0);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(&o.server_name)
                        .font(bold(22.0))
                        .color(c::TEXT_STRONG),
                );
                if o.can(Permission::ChannelCreate) {
                    ui.add_space(8.0);
                    if widgets::primary_button(
                        ui,
                        icon::PLUS,
                        tr("Create channel…", "Создать канал…"),
                    )
                    .clicked()
                    {
                        act.push(Action::OpenAdmin(AdminDialog::Create {
                            name: String::new(),
                        }));
                    }
                }
                ui.horizontal(|ui| server_buttons(ui, o, act));
                ui.add_space(8.0);
                kv(ui, tr("Address", "Адрес"), &o.address);
                kv(
                    ui,
                    tr("Ping", "Пинг"),
                    &tf!("{} ms", "{} мс", o.link.conn().rtt().as_millis()),
                );
                if let Some(rtt) = o.link.control_rtt() {
                    let text = match rtt.as_millis() {
                        0 => tr("<1 ms", "<1 мс").to_owned(),
                        ms => tf!("{ms} ms", "{ms} мс"),
                    };
                    kv(ui, tr("Response", "Отклик"), &text);
                }
                kv(ui, tr("Online", "В сети"), &o.users.len().to_string());
                kv(ui, tr("Channels", "Каналов"), &o.channels.len().to_string());
                kv(ui, tr("You", "Вы"), &o.nick(o.me));
                if let Some(u) = o.users.get(&o.me) {
                    kv(ui, tr("Your role", "Ваша роль"), role_name(u.role));
                }
                if let Some(a) = &o.audio {
                    ui.add_space(8.0);
                    ui.label(secondary(tr("Sound", "Звук")));
                    ui.label(
                        RichText::new(&a.input_name)
                            .font(regular(13.0))
                            .color(c::TEXT),
                    );
                    ui.label(
                        RichText::new(&a.output_name)
                            .font(regular(13.0))
                            .color(c::TEXT),
                    );
                }
            }
            Selected::Channel(id) => {
                let mine = o.my_channel() == id;
                widgets::icon_circle(ui, icon::SPEAKER_HIGH, c::ACCENT, c::ACCENT_CIRCLE, 44.0);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(o.channel_name(id))
                        .font(bold(22.0))
                        .color(c::TEXT_STRONG),
                );
                ui.add_space(8.0);
                let n = o.users.values().filter(|u| u.channel == id).count();
                kv(ui, tr("People", "Участников"), &n.to_string());
                kv(ui, tr("Codec", "Кодек"), tr("Opus, 20 ms", "Opus, 20 мс"));
                ui.add_space(12.0);
                if mine {
                    ui.label(secondary(tr("You are in this channel", "Вы в этом канале")));
                } else if widgets::primary_button(
                    ui,
                    icon::SIGN_IN,
                    tr("Join channel", "Перейти в канал"),
                )
                .clicked()
                {
                    act.push(Action::Join(id));
                }
                ui.add_space(8.0);
                channel_admin_buttons(ui, o, id, act);
            }
            Selected::User(id) => {
                let Some(u) = o.users.get(&id) else {
                    return;
                };
                let talking = self.speaking(o, u);
                widgets::avatar(ui, &u.nickname, c::BLUE, c::BLUE_CIRCLE, 56.0, talking);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(&u.nickname)
                        .font(bold(22.0))
                        .color(c::TEXT_STRONG),
                );
                if id == o.me {
                    ui.label(secondary(tr("this is you", "это вы")));
                }
                ui.add_space(8.0);
                if can_manage(o, u) {
                    ui.horizontal_wrapped(|ui| user_buttons(ui, o, u, act));
                    ui.add_space(8.0);
                }
                kv(ui, tr("Role", "Роль"), role_name(u.role));
                kv(ui, tr("Channel", "Канал"), o.channel_name(u.channel));
                kv(
                    ui,
                    tr("Microphone", "Микрофон"),
                    if u.server_muted {
                        tr("muted by a moderator", "заглушён модератором")
                    } else if u.muted {
                        tr("off", "выключен")
                    } else {
                        tr("on", "включён")
                    },
                );
                kv(
                    ui,
                    tr("Sound", "Звук"),
                    if u.deafened {
                        tr("off", "выключен")
                    } else {
                        tr("on", "включён")
                    },
                );
                kv(
                    ui,
                    tr("Now", "Сейчас"),
                    if talking {
                        tr("talking", "говорит")
                    } else {
                        tr("silent", "молчит")
                    },
                );
            }
        }
    }

    fn tree(&mut self, ui: &mut Ui) {
        let mut act = Vec::new();
        Frame::new()
            .fill(c::SECTION)
            .corner_radius(size::SECTION_RADIUS)
            .inner_margin(Margin::same(size::SECTION_PAD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(ui.available_height());
                match self.online() {
                    None => self.empty_state(ui, &mut act),
                    Some(o) => {
                        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                            self.tree_rows(ui, o, &mut act);
                        });
                    }
                }
            });
        self.actions.extend(act);
    }

    fn empty_state(&self, ui: &mut Ui, act: &mut Vec<Action>) {
        let connecting = matches!(self.conn, Conn::Connecting { .. });
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            widgets::icon_circle(ui, icon::PLUGS, c::ACCENT, c::ACCENT_CIRCLE, 56.0);
            ui.add_space(8.0);
            let t = if connecting {
                tr("Connecting…", "Подключение…")
            } else {
                tr("No connection", "Нет подключения")
            };
            ui.label(RichText::new(t).font(bold(22.0)).color(c::TEXT_STRONG));
            ui.label(secondary(tr(
                "Choose a bookmark or connect to a new server",
                "Выберите закладку или подключитесь к новому серверу",
            )));
            ui.add_space(12.0);
            ui.allocate_ui(egui::vec2(260.0, 44.0), |ui| {
                if widgets::primary_button(
                    ui,
                    icon::PLUGS_CONNECTED,
                    tr("Connect…", "Подключиться…"),
                )
                .clicked()
                {
                    act.push(Action::OpenConnect);
                }
            });
        });
        if !self.cfg.bookmarks.is_empty() {
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(glyph(icon::BOOKMARK_SIMPLE, 18.0, c::ORANGE));
                ui.label(
                    RichText::new(tr("Bookmarks", "Закладки"))
                        .font(semibold(16.0))
                        .color(c::TEXT_STRONG),
                );
            });
            ui.add_space(4.0);
            for b in &self.cfg.bookmarks {
                let r = widgets::tree_row(ui, 0.0, false, |ui| {
                    ui.label(glyph(icon::HARD_DRIVES, 16.0, c::ACCENT));
                    ui.label(title(&b.name));
                    ui.label(secondary(&b.address));
                });
                if r.clicked() && !connecting {
                    act.push(Action::Connect(b.clone()));
                }
            }
        }
    }

    fn tree_rows(&self, ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing.y = 2.0;
        let r = widgets::tree_row(ui, 0.0, self.selected == Selected::Server, |ui| {
            ui.label(glyph(icon::HARD_DRIVES, 17.0, c::ACCENT));
            ui.label(
                RichText::new(&o.server_name)
                    .font(semibold(15.0))
                    .color(c::TEXT_STRONG),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(secondary(&tf!("{} online", "{} в сети", o.users.len())));
            });
        });
        if r.clicked() {
            act.push(Action::Select(Selected::Server));
        }
        if o.can(Permission::ChannelCreate) {
            r.context_menu(|ui| {
                if ui.button(tr("Create channel…", "Создать канал…")).clicked() {
                    act.push(Action::OpenAdmin(AdminDialog::Create {
                        name: String::new(),
                    }));
                    ui.close();
                }
                server_buttons(ui, o, act);
            });
        }
        let mine = o.my_channel();
        for ch in &o.channels {
            let users: Vec<&User> = o.users.values().filter(|u| u.channel == ch.id).collect();
            let is_mine = ch.id == mine;
            let r = widgets::tree_row(ui, 18.0, self.selected == Selected::Channel(ch.id), |ui| {
                let color = if is_mine { c::ACCENT } else { c::GREY };
                ui.label(glyph(icon::SPEAKER_HIGH, 16.0, color));
                let font = if is_mine {
                    semibold(14.0)
                } else {
                    regular(14.0)
                };
                ui.label(RichText::new(&ch.name).font(font).color(c::TEXT));
                if !users.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(secondary(&users.len().to_string()));
                    });
                }
            });
            if r.clicked() {
                act.push(Action::Select(Selected::Channel(ch.id)));
            }
            if r.double_clicked() {
                act.push(Action::Join(ch.id));
            }
            r.on_hover_text(tr("Double-click to join", "Двойной щелчок — перейти"))
                .context_menu(|ui| {
                    if ui
                        .add_enabled(!is_mine, Button::new(tr("Join channel", "Перейти в канал")))
                        .clicked()
                    {
                        act.push(Action::Join(ch.id));
                        ui.close();
                    }
                    channel_admin_buttons(ui, o, ch.id, act);
                });
            for u in users {
                let talking = self.speaking(o, u);
                let r = widgets::tree_row(ui, 44.0, self.selected == Selected::User(u.id), |ui| {
                    widgets::status_dot(ui, talking);
                    let me = u.id == o.me;
                    let font = if me { semibold(14.0) } else { regular(14.0) };
                    let color = if talking { c::TEXT_STRONG } else { c::TEXT };
                    ui.label(RichText::new(&u.nickname).font(font).color(color));
                    if me {
                        ui.label(secondary(tr("(you)", "(вы)")));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((g, color)) = role_icon(u.role) {
                            ui.label(glyph(g, 14.0, color))
                                .on_hover_text(role_name(u.role));
                        }
                        if u.server_muted {
                            ui.label(glyph(icon::PROHIBIT, 14.0, c::RED))
                                .on_hover_text(tr("Muted by a moderator", "Заглушён модератором"));
                        }
                        if u.deafened {
                            ui.label(glyph(icon::SPEAKER_SLASH, 14.0, c::RED));
                        }
                        if u.muted {
                            ui.label(glyph(icon::MICROPHONE_SLASH, 14.0, c::RED));
                        }
                    });
                });
                if r.clicked() {
                    act.push(Action::Select(Selected::User(u.id)));
                }
                if can_manage(o, u) {
                    r.context_menu(|ui| user_buttons(ui, o, u, act));
                }
            }
        }
    }

    fn connect_dialog(&mut self, ctx: &egui::Context, root: egui::Id) {
        if !self.connect.open {
            return;
        }
        let mut submit = false;
        let mut cancel = false;
        let f = &mut self.connect;
        let r = Modal::new(root.with("connect")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(tr("Connect", "Подключение"))
                    .font(bold(22.0))
                    .color(c::TEXT_STRONG),
            );
            ui.add_space(10.0);
            field(
                ui,
                tr("Server address", "Адрес сервера"),
                &mut f.address,
                tr(
                    "example.org or 203.0.113.5:7443",
                    "example.org или 203.0.113.5:7443",
                ),
            );
            field(
                ui,
                tr(
                    "Certificate fingerprint (optional)",
                    "Отпечаток сертификата (необязательно)",
                ),
                &mut f.fingerprint,
                tr(
                    "remembered on the first connection",
                    "запомнится при первом подключении",
                ),
            );
            field(
                ui,
                tr("Nickname", "Ник"),
                &mut f.nickname,
                tr("how others see you", "как вас будут видеть"),
            );
            ui.checkbox(&mut f.save, tr("Save to bookmarks", "Сохранить в закладки"));
            if f.save {
                field(
                    ui,
                    tr("Bookmark name", "Название закладки"),
                    &mut f.name,
                    tr("for example, My team", "например, Команда"),
                );
            }
            if let Some(e) = &f.error {
                ui.add_space(4.0);
                ui.label(RichText::new(e).font(regular(13.0)).color(c::RED));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.allocate_ui(egui::vec2(180.0, 40.0), |ui| {
                    if widgets::primary_button(
                        ui,
                        icon::PLUGS_CONNECTED,
                        tr("Connect", "Подключиться"),
                    )
                    .clicked()
                    {
                        submit = true;
                    }
                });
                if ui.button(tr("Cancel", "Отмена")).clicked() {
                    cancel = true;
                }
            });
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            }
        });
        if r.should_close() || cancel {
            self.connect.open = false;
            return;
        }
        if !submit {
            return;
        }
        let f = &mut self.connect;
        let Some(nick) = validate_nickname(&f.nickname) else {
            f.error = Some(
                tr(
                    "Nickname: 1 to 32 characters, no control characters",
                    "Ник: от 1 до 32 символов, без управляющих символов",
                )
                .into(),
            );
            return;
        };
        if f.address.trim().is_empty() {
            f.error = Some(tr("Enter the server address", "Укажите адрес сервера").into());
            return;
        }
        if !f.fingerprint.trim().is_empty() && f.fingerprint.trim().parse::<Fingerprint>().is_err()
        {
            f.error = Some(
                tr(
                    "The fingerprint does not look like SHA-256 (64 hex characters)",
                    "Отпечаток не похож на SHA-256 (64 hex-символа)",
                )
                .into(),
            );
            return;
        }
        let b = Bookmark {
            name: if f.name.trim().is_empty() {
                f.address.trim().to_owned()
            } else {
                f.name.trim().to_owned()
            },
            address: f.address.trim().to_owned(),
            fingerprint: f.fingerprint.trim().to_owned(),
        };
        f.open = false;
        f.error = None;
        let save = f.save;
        self.cfg.nickname = nick;
        if save && !self.cfg.bookmarks.iter().any(|x| x.address == b.address) {
            self.cfg.bookmarks.push(b.clone());
        }
        self.save_config();
        self.actions.push(Action::Connect(b));
    }

    fn admin_dialog(&mut self, ctx: &egui::Context, root: egui::Id) {
        let Some(d) = &mut self.admin_dialog else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let r = Modal::new(root.with("admin")).show(ctx, |ui| {
            ui.set_width(380.0);
            let (heading, button) = match d {
                AdminDialog::Create { .. } => (tr("New channel", "Новый канал"), tr("Create", "Создать")),
                AdminDialog::Rename { .. } => (tr("Rename channel", "Переименовать канал"), tr("Save", "Сохранить")),
                AdminDialog::Delete { .. } => (tr("Delete channel", "Удалить канал"), tr("Delete", "Удалить")),
                AdminDialog::Claim { .. } => (tr("Become owner", "Стать владельцем"), tr("Confirm", "Подтвердить")),
                AdminDialog::Kick { .. } => (tr("Kick from the server", "Отключить от сервера"), tr("Kick", "Отключить")),
                AdminDialog::Ban { .. } => (tr("Ban", "Забанить"), tr("Ban", "Забанить")),
                AdminDialog::Transfer { .. } => (tr("Transfer the server", "Передать сервер"), tr("Transfer", "Передать")),
            };
            ui.label(
                RichText::new(heading)
                    .font(bold(22.0))
                    .color(c::TEXT_STRONG),
            );
            ui.add_space(10.0);
            match d {
                AdminDialog::Create { name } | AdminDialog::Rename { name, .. } => {
                    field(ui, tr("Name", "Название"), name, tr("up to 40 characters", "до 40 символов"));
                }
                AdminDialog::Delete { name, .. } => {
                    ui.label(tf!(
                        "Delete channel “{name}”? Its people move to the first channel.", "Удалить канал «{name}»? Его участники перейдут в первый канал."
                    ));
                }
                AdminDialog::Claim { token } => {
                    field(ui, tr("One-time token", "Одноразовый токен"), token, tr("32 characters", "32 символа"));
                    ui.label(secondary(
                        tr("This command on the server prints the token: teamsay-server owner-token. The previous owner becomes an administrator.", "Токен печатает команда на сервере: teamsay-server owner-token. \
                         Прежний владелец станет администратором."),
                    ));
                }
                AdminDialog::Kick { name, reason, .. } => {
                    ui.label(tf!("“{name}” will be able to connect again.", "«{name}» сможет подключиться снова."));
                    ui.add_space(6.0);
                    field(ui, tr("Reason (optional)", "Причина (необязательно)"), reason, tr("the user will see it", "её увидит участник"));
                }
                AdminDialog::Ban {
                    name,
                    reason,
                    minutes,
                    ..
                } => {
                    ui.label(tf!("“{name}” will not be able to connect.", "«{name}» не сможет подключиться."));
                    ui.add_space(6.0);
                    ui.label(secondary(tr("Duration", "Срок")));
                    ui.horizontal_wrapped(|ui| {
                        for (m, label) in ban_terms() {
                            ui.radio_value(minutes, m, label);
                        }
                    });
                    ui.add_space(4.0);
                    field(ui, tr("Reason (optional)", "Причина (необязательно)"), reason, tr("the user will see it", "её увидит участник"));
                }
                AdminDialog::Transfer { name, .. } => {
                    ui.label(tf!(
                        "“{name}” becomes the owner and you become an administrator. Only the new owner or a command on the server can give it back.", "Владельцем станет «{name}», а вы — администратором. Вернуть сервер \
                         сможет только новый владелец или команда на сервере."
                    ));
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.allocate_ui(egui::vec2(180.0, 40.0), |ui| {
                    submit = widgets::primary_button(ui, icon::CHECK, button).clicked();
                });
                cancel = ui.button(tr("Cancel", "Отмена")).clicked();
            });
            // What cannot be undone needs a click.
            if !matches!(d, AdminDialog::Delete { .. } | AdminDialog::Transfer { .. })
                && ui.input(|i| i.key_pressed(Key::Enter))
            {
                submit = true;
            }
        });
        if r.should_close() || cancel {
            self.admin_dialog = None;
            return;
        }
        if !submit {
            return;
        }
        let request = match d.clone() {
            AdminDialog::Create { name } => validate_name(&name, MAX_CHANNEL_NAME_CHARS)
                .map(|name| Request::CreateChannel { name }),
            AdminDialog::Rename { channel, name } => validate_name(&name, MAX_CHANNEL_NAME_CHARS)
                .map(|name| Request::RenameChannel { channel, name }),
            AdminDialog::Delete { channel, .. } => Some(Request::DeleteChannel { channel }),
            AdminDialog::Claim { token } => {
                let token = token.trim().to_owned();
                (!token.is_empty()).then_some(Request::ClaimOwner {
                    token: OwnerToken(token),
                })
            }
            AdminDialog::Kick { user, reason, .. } => {
                validate_reason(&reason).map(|reason| Request::Kick { user, reason })
            }
            AdminDialog::Ban {
                user,
                reason,
                minutes,
                ..
            } => validate_reason(&reason).map(|reason| Request::Ban {
                user,
                minutes,
                reason,
            }),
            AdminDialog::Transfer { user, .. } => Some(Request::SetRole {
                user,
                role: Role::Owner,
            }),
        };
        // Not valid yet: the window stays open.
        let Some(request) = request else {
            return;
        };
        self.admin_dialog = None;
        if let Some(o) = self.online() {
            o.link.send(request);
        }
    }

    /// Bans or the audit log.
    fn list_dialog(&mut self, ctx: &egui::Context, root: egui::Id) {
        let Some(w) = &self.list_window else {
            return;
        };
        let mut act = Vec::new();
        let mut close = false;
        let r = Modal::new(root.with("list")).show(ctx, |ui| {
            ui.set_width(560.0);
            let heading = match w {
                ListWindow::Bans(_) => tr("Bans", "Баны"),
                ListWindow::Audit(_) => tr("Audit log", "Журнал действий"),
            };
            ui.label(
                RichText::new(heading)
                    .font(bold(22.0))
                    .color(c::TEXT_STRONG),
            );
            ui.add_space(8.0);
            ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let next = match w {
                        ListWindow::Bans(p) => {
                            pages(ui, p, tr("No bans", "Банов нет"), |ui, b| {
                                ban_row(ui, b, &mut act);
                            })
                            .map(|b| Request::ListBans { before: b.id })
                        }
                        ListWindow::Audit(p) => pages(
                            ui,
                            p,
                            tr("Nothing here yet", "Действий пока не было"),
                            audit_row,
                        )
                        .map(|e| Request::ListAudit { before: e.id }),
                    };
                    act.extend(next.map(Action::Ask));
                });
            ui.add_space(10.0);
            close = ui.button(tr("Close", "Закрыть")).clicked();
        });
        // A window opened on top gets the Esc key.
        if close || (r.should_close() && self.admin_dialog.is_none()) {
            self.list_window = None;
        }
        self.actions.extend(act);
    }

    /// Blocks the connection and explains; only an explicit choice trusts the new
    /// certificate (PRD §10).
    fn cert_changed_dialog(&mut self, ctx: &egui::Context, root: egui::Id) {
        let Some(ch) = &self.cert_changed else {
            return;
        };
        let mut trust = false;
        let mut cancel = false;
        let r = Modal::new(root.with("cert-changed")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(
                RichText::new(tr("The server's certificate has changed", "Сертификат сервера изменился"))
                    .font(bold(22.0))
                    .color(c::RED),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(tf!(
                    "Server {} presented a different certificate than before. This happens when an administrator reinstalled the server, or when someone is intercepting the connection. The connection was stopped.", "Сервер {} предъявил не тот сертификат, что при прошлых подключениях. \
                     Так бывает, если администратор переустановил сервер, — или если \
                     кто-то перехватывает соединение. Подключение остановлено.",
                    ch.bookmark.address.trim()
                ))
                .font(regular(14.0))
                .color(c::TEXT),
            );
            ui.add_space(8.0);
            ui.label(secondary(tr("Before", "Был")));
            ui.label(RichText::new(ch.expected.to_string()).font(regular(11.0)));
            ui.label(secondary(tr("Now", "Сейчас")));
            ui.label(RichText::new(ch.presented.to_string()).font(regular(11.0)));
            ui.add_space(8.0);
            ui.label(secondary(
                tr("Compare the new fingerprint with the administrator (command teamsay-server fingerprint).", "Сверьте новый отпечаток с администратором (команда teamsay-server fingerprint)."),
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Cancel", "Отмена")).clicked() {
                    cancel = true;
                }
                if ui
                    .button(RichText::new(tr("Trust the new certificate", "Доверять новому сертификату")).color(c::RED))
                    .clicked()
                {
                    trust = true;
                }
            });
        });
        if trust {
            let ch = self.cert_changed.take().expect("shown above");
            let key = server_key(&ch.bookmark.address);
            if let Err(e) = self.known.remember(&key, ch.presented) {
                self.error(tf!(
                    "Could not save the server's fingerprint: {e}",
                    "Не удалось сохранить отпечаток сервера: {e}"
                ));
            }
            // A fingerprint pinned in a bookmark is replaced too.
            let mut b = ch.bookmark;
            if !b.fingerprint.trim().is_empty() {
                b.fingerprint = ch.presented.to_string();
                for x in &mut self.cfg.bookmarks {
                    if x.address == b.address {
                        x.fingerprint = b.fingerprint.clone();
                    }
                }
                self.save_config();
            }
            self.info(tf!(
                "The server's new certificate is accepted ({})",
                "Новый сертификат сервера принят ({})",
                short_fp(&ch.presented)
            ));
            self.actions.push(Action::Connect(b));
        } else if cancel || r.should_close() {
            self.cert_changed = None;
        }
    }

    fn settings_dialog(&mut self, ctx: &egui::Context, root: egui::Id) {
        let Some(form) = &mut self.settings else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let r = Modal::new(root.with("settings")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(
                RichText::new(tr("Settings", "Настройки"))
                    .font(bold(22.0))
                    .color(c::TEXT_STRONG),
            );
            ui.add_space(10.0);
            ui.label(secondary(tr("Language", "Язык")));
            ui.horizontal(|ui| {
                for l in Lang::ALL {
                    ui.radio_value(&mut form.draft.language, l, l.name());
                }
            });
            ui.add_space(6.0);
            device_combo(ui, tr("Microphone", "Микрофон"), &mut form.draft.input, &form.inputs);
            device_combo(
                ui,
                tr("Speakers or headphones", "Динамики или наушники"),
                &mut form.draft.output,
                &form.outputs,
            );
            ui.add_space(6.0);
            ui.label(secondary(tr("Voice transmission", "Передача голоса")));
            let mut ptt = !form.draft.ptt.is_empty();
            ui.horizontal(|ui| {
                if ui.radio(ptt, "Push-to-talk").clicked() && !ptt {
                    ptt = true;
                    form.draft.ptt = DEFAULT_PTT.into();
                }
                if ui.radio(!ptt, tr("Open microphone", "Открытый микрофон")).clicked() {
                    ptt = false;
                    form.draft.ptt.clear();
                }
            });
            if ptt {
                ComboBox::from_id_salt("ptt-key")
                    .selected_text(form.draft.ptt.clone())
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for k in PTT_KEYS {
                            ui.selectable_value(&mut form.draft.ptt, k.to_owned(), k);
                        }
                    });
                ui.label(secondary(
                    tr("The key also works while the window is in the background or a game is open.", "Клавиша работает и когда окно в фоне или открыта игра."),
                ));
                if cfg!(target_os = "macos") {
                    ui.label(secondary(
                        tr("Allow this for TeamSay: System Settings → Privacy & Security → Accessibility.", "Разрешите это TeamSay: Системные настройки → Конфиденциальность \
                         и безопасность → Универсальный доступ."),
                    ));
                }
            }
            ui.add_space(10.0);
            ui.label(secondary(tr("Window", "Окно")));
            ui.checkbox(
                &mut form.draft.close_to_tray,
                tr("Closing the window keeps TeamSay in the tray", "Закрытие окна убирает TeamSay в трей"),
            );
            ui.checkbox(
                &mut form.draft.minimize_to_tray,
                tr("Minimizing hides it to the tray and frees memory", "Сворачивание убирает в трей и освобождает память"),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.allocate_ui(egui::vec2(160.0, 40.0), |ui| {
                    if widgets::primary_button(ui, icon::CHECK, tr("Save", "Сохранить")).clicked() {
                        save = true;
                    }
                });
                if ui.button(tr("Cancel", "Отмена")).clicked() {
                    cancel = true;
                }
            });
        });
        if r.should_close() || cancel {
            self.settings = None;
            return;
        }
        if save {
            let draft = self.settings.take().expect("open").draft;
            let audio_changed = (&draft.input, &draft.output, &draft.ptt)
                != (&self.cfg.input, &self.cfg.output, &self.cfg.ptt);
            self.cfg.language = draft.language;
            lang::set(draft.language);
            self.cfg.input = draft.input;
            self.cfg.output = draft.output;
            self.cfg.ptt = draft.ptt;
            self.cfg.close_to_tray = draft.close_to_tray;
            self.cfg.minimize_to_tray = draft.minimize_to_tray;
            self.save_config();
            if audio_changed {
                self.restart_audio();
            }
        }
    }
}

fn channel_admin_buttons(ui: &mut Ui, o: &Online, channel: u32, act: &mut Vec<Action>) {
    let name = o.channel_name(channel).to_owned();
    if o.can(Permission::ChannelEdit) && ui.button(tr("Rename…", "Переименовать…")).clicked()
    {
        act.push(Action::OpenAdmin(AdminDialog::Rename {
            channel,
            name: name.clone(),
        }));
        ui.close();
    }
    if o.can(Permission::ChannelDelete) {
        let last = o.channels.len() == 1;
        if ui
            .add_enabled(!last, Button::new(tr("Delete…", "Удалить…")))
            .clicked()
        {
            act.push(Action::OpenAdmin(AdminDialog::Delete { channel, name }));
            ui.close();
        }
    }
}

fn server_buttons(ui: &mut Ui, o: &Online, act: &mut Vec<Action>) {
    if o.can(Permission::UserBan) && ui.button(tr("Bans…", "Баны…")).clicked() {
        act.push(Action::OpenBans);
        ui.close();
    }
    if o.can(Permission::AuditRead) && ui.button(tr("Audit log…", "Журнал…")).clicked() {
        act.push(Action::OpenAudit);
        ui.close();
    }
}

/// Whether [`user_buttons`] has any button for `u`: the least a role can do to others
/// is muting.
fn can_manage(o: &Online, u: &User) -> bool {
    o.role().can_over(Permission::UserMute, u.role)
}

fn user_buttons(ui: &mut Ui, o: &Online, u: &User, act: &mut Vec<Action>) {
    if !can_manage(o, u) {
        return;
    }
    let (me, user) = (o.role(), u.id);
    let name = || u.nickname.clone();
    let mut add = |ui: &mut Ui, label: &str, action: &dyn Fn() -> Action| {
        if ui.button(label).clicked() {
            act.push(action());
            ui.close();
        }
    };
    let mute = if u.server_muted {
        tr("Unmute", "Вернуть голос")
    } else {
        tr("Mute for everyone", "Заглушить для всех")
    };
    add(ui, mute, &|| {
        Action::Ask(Request::SetServerMute {
            user,
            muted: !u.server_muted,
        })
    });
    if me.can_over(Permission::UserKick, u.role) {
        add(ui, tr("Kick…", "Отключить…"), &|| {
            Action::OpenAdmin(AdminDialog::Kick {
                user,
                name: name(),
                reason: String::new(),
            })
        });
    }
    if me.can_over(Permission::UserBan, u.role) {
        add(ui, tr("Ban…", "Забанить…"), &|| {
            Action::OpenAdmin(AdminDialog::Ban {
                user,
                name: name(),
                reason: String::new(),
                minutes: ban_terms()[0].0,
            })
        });
    }
    for (role, label) in [
        (
            Role::Admin,
            tr("Make administrator", "Сделать администратором"),
        ),
        (Role::Moderator, tr("Make moderator", "Сделать модератором")),
        (Role::Member, tr("Make member", "Сделать участником")),
    ] {
        if role != u.role && me.can_assign(u.role, role) {
            add(ui, label, &|| Action::Ask(Request::SetRole { user, role }));
        }
    }
    if me.can_assign(u.role, Role::Owner) {
        add(
            ui,
            tr("Transfer the server…", "Передать сервер…"),
            &|| Action::OpenAdmin(AdminDialog::Transfer { user, name: name() }),
        );
    }
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::Member => tr("member", "участник"),
        Role::Moderator => tr("moderator", "модератор"),
        Role::Admin => tr("administrator", "администратор"),
        Role::Owner => tr("owner", "владелец"),
    }
}

fn role_icon(r: Role) -> Option<(&'static str, egui::Color32)> {
    match r {
        Role::Member => None,
        Role::Moderator => Some((icon::SHIELD, c::BLUE)),
        Role::Admin => Some((icon::SHIELD_STAR, c::ORANGE)),
        Role::Owner => Some((icon::CROWN_SIMPLE, c::ORANGE)),
    }
}

/// Draws the loaded rows; returns the last one if the user asks for more.
fn pages<'a, T>(
    ui: &mut Ui,
    p: &'a Pages<T>,
    empty: &str,
    mut row: impl FnMut(&mut Ui, &T),
) -> Option<&'a T> {
    let Some(items) = &p.items else {
        ui.label(secondary(tr("Loading…", "Загрузка…")));
        return None;
    };
    if items.is_empty() {
        ui.label(secondary(empty));
    }
    for i in items {
        row(ui, i);
    }
    if p.more && ui.button(tr("Show more", "Показать ещё")).clicked() {
        items.last()
    } else {
        None
    }
}

fn ban_row(ui: &mut Ui, b: &Ban, act: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 130.0).max(100.0));
            ui.label(title(&b.nickname));
            let term = match b.until {
                0 => tr("forever", "навсегда").to_owned(),
                t => tf!("{} left", "осталось {}", time_left(t)),
            };
            let mut text = tf!("{term} · banned by {}", "{term} · забанил {}", b.by);
            if !b.reason.is_empty() {
                text += &format!(" · {}", b.reason);
            }
            ui.label(secondary(&text));
        });
        if ui.button(tr("Unban", "Снять бан")).clicked() {
            act.push(Action::Ask(Request::Unban { user: b.user }));
            act.push(Action::Ask(Request::ListBans { before: 0 }));
        }
    });
}

fn audit_row(ui: &mut Ui, e: &AuditEntry) {
    let actor = match e.actor {
        0 => tr("Server console", "Консоль сервера"),
        _ => &e.actor_name,
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.label(secondary(&time_ago(e.time)));
        ui.label(
            RichText::new(actor)
                .font(semibold(14.0))
                .color(c::ACCENT_TEXT),
        );
        ui.label(
            RichText::new(audit_text(e))
                .font(regular(14.0))
                .color(c::TEXT),
        );
    });
}

fn audit_text(e: &AuditEntry) -> String {
    let (target, detail) = (&e.target_name, &e.detail);
    let because = if detail.is_empty() {
        String::new()
    } else {
        tf!(", reason: {detail}", ", причина: {detail}")
    };
    match e.action {
        AuditAction::ChannelCreated => {
            tf!("created channel “{target}”", "создание канала «{target}»")
        }
        AuditAction::ChannelRenamed => tf!(
            "renamed channel “{target}” to “{detail}”",
            "переименование канала «{target}» в «{detail}»"
        ),
        AuditAction::ChannelDeleted => {
            tf!("deleted channel “{target}”", "удаление канала «{target}»")
        }
        AuditAction::RoleChanged => {
            let role = Role::from_name(detail).map_or(detail.as_str(), |r| role_name(r));
            tf!("role for {target}: {role}", "роль для {target}: {role}")
        }
        AuditAction::OwnerClaimed => tr(
            "became the owner with a token",
            "получение прав владельца по токену",
        )
        .into(),
        AuditAction::Muted => tf!("muted {target}", "заглушение {target}"),
        AuditAction::Unmuted => tf!("unmuted {target}", "возврат голоса {target}"),
        AuditAction::Kicked => tf!("kicked {target}{because}", "отключение {target}{because}"),
        AuditAction::Banned => {
            let term = match e.minutes {
                0 => tr("forever", "навсегда").to_owned(),
                m => tf!("for {}", "на {}", duration(u64::from(m) * 60)),
            };
            tf!(
                "banned {target} {term}{because}",
                "бан {target} {term}{because}"
            )
        }
        AuditAction::Unbanned => tf!("unbanned {target}", "снятие бана с {target}"),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Until a Unix time. By this computer's clock, so only roughly.
fn time_left(until: u64) -> String {
    duration(until.saturating_sub(unix_now()))
}

fn time_ago(time: u64) -> String {
    match unix_now().saturating_sub(time) {
        0..60 => tr("just now", "только что").into(),
        s => tf!("{} ago", "{} назад", duration(s)),
    }
}

/// In the largest whole unit, at least a minute.
fn duration(seconds: u64) -> String {
    match seconds / 60 {
        0 => tr("1 min", "1 мин").into(),
        m @ 1..60 => tf!("{m} min", "{m} мин"),
        m @ 60..1440 => tf!("{} h", "{} ч", m / 60),
        m => tf!("{} d", "{} дн.", m / 1440),
    }
}

fn log_line(ui: &mut Ui, l: &Line) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        match l.kind {
            Kind::Info => {
                ui.label(
                    RichText::new(&l.text)
                        .font(regular(13.0))
                        .color(c::TEXT_SECONDARY),
                );
            }
            Kind::Error => {
                ui.label(RichText::new(&l.text).font(regular(13.0)).color(c::RED));
            }
            Kind::Chat => {
                if let Some(from) = &l.from {
                    ui.label(
                        RichText::new(from)
                            .font(semibold(14.0))
                            .color(c::ACCENT_TEXT),
                    );
                }
                ui.label(RichText::new(&l.text).font(regular(14.0)).color(c::TEXT));
            }
        }
    });
}

fn kv(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(secondary(key));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).font(semibold(14.0)).color(c::TEXT));
        });
    });
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(secondary(label));
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .margin(Margin::symmetric(14, 8))
            .desired_width(f32::INFINITY),
    );
    ui.add_space(4.0);
}

fn device_combo(ui: &mut Ui, label: &str, value: &mut String, names: &[String]) {
    ui.label(secondary(label));
    let shown = if value.is_empty() {
        tr("Default", "По умолчанию").to_owned()
    } else {
        value.clone()
    };
    ComboBox::from_id_salt(label)
        .selected_text(shown)
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), tr("Default", "По умолчанию"));
            for n in names {
                ui.selectable_value(value, n.clone(), n);
            }
        });
    ui.add_space(4.0);
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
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
