//! The network side of a client session: QUIC connection, control stream and
//! voice datagrams, driven by one task on the caller's Tokio runtime.
//!
//! A lost connection is made again by the same task (ADR-0012): the [`Link`], its
//! audio channels and its event queue stay, the user's channel and mute state are
//! restored.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::channel::Password;
use teamsay_protocol::control::lobby;
use teamsay_protocol::control::{
    ChatTarget, ClientMsg, ErrorCode, PublicKey, RefuseReason, Request, ServerMsg, Snapshot,
    StateEvent,
};
use teamsay_protocol::moderation::{AuditEntry, Ban, MAX_REASON_CHARS};
use teamsay_protocol::voice::{ClientVoice, ServerVoice};
use teamsay_transport::auth::ClientKey;
use teamsay_transport::control::{Welcome, read_frame, write_frames};
use teamsay_transport::quinn::{Connection, ConnectionError, Endpoint, RecvStream, SendStream};
use teamsay_transport::seal::{FrameHead, Sealer};
use teamsay_transport::{
    CLOSE_BANNED, CLOSE_KICKED, CLOSE_NO_LOBBY, CLOSE_REPLACED, Fingerprint, TransportError, Trust,
};

use crate::control::{ControlState, PING_INTERVAL};
use crate::pipeline::{Incoming, Outgoing, Stats};
use crate::vault::Vault;

/// Delay before the first reconnect attempt, doubled for each next one.
const BACKOFF_FIRST: Duration = Duration::from_millis(500);
/// Longest delay: with the connect timeout it keeps recovery within 10 s of the
/// network coming back (PRD §13).
const BACKOFF_MAX: Duration = Duration::from_secs(4);
/// A session shorter than this does not reset the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(10);
/// The server hears at most this often that the user is not away. It counts in minutes.
const ACTIVE_INTERVAL: Duration = Duration::from_secs(30);

/// From the network task to the UI.
#[derive(Debug)]
pub enum Event {
    /// A change to the channels and users known so far.
    State(StateEvent),
    /// Replaces all channels and users: an event was missed.
    Snapshot(Snapshot),
    Chat {
        from: u32,
        target: ChatTarget,
        text: String,
    },
    /// The answer to `Request::ListBans`, `before` as in the request.
    Bans { before: u32, bans: Vec<Ban> },
    /// The answer to `Request::ListAudit`.
    Audit {
        before: u32,
        entries: Vec<AuditEntry>,
    },
    /// A message came that this client cannot open.
    ChatLost { from: u32, target: ChatTarget },
    /// A request was not carried out.
    RequestFailed {
        request: Request,
        error: RequestError,
    },
    /// The connection was lost; attempt number `attempt` (from 1) follows.
    Reconnecting { attempt: u32, reason: String },
    /// Connected again. Replaces everything known from the previous `Welcome`.
    Reconnected(Welcome),
    /// The session is over and will not be made again; no more events follow.
    /// May be a [`TransportError`], [`Replaced`], [`Removed`] or [`NoLobby`].
    Closed(anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    Refused(ErrorCode),
    /// No connection, or it was lost before the server confirmed the request.
    Disconnected,
}

/// The same identity connected from elsewhere.
#[derive(Debug)]
pub struct Replaced;

impl std::fmt::Display for Replaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("replaced by a new session of the same user")
    }
}

impl std::error::Error for Replaced {}

/// Kicked or banned by a moderator while connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub banned: bool,
    /// May be empty.
    pub reason: String,
}

impl std::fmt::Display for Removed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if self.banned { "banned" } else { "kicked" };
        write!(f, "{what} by a moderator: {:?}", self.reason)
    }
}

impl std::error::Error for Removed {}

/// The lobby does not exist, or no longer.
#[derive(Debug)]
pub struct NoLobby;

impl std::fmt::Display for NoLobby {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("there is no such lobby")
    }
}

impl std::error::Error for NoLobby {}

/// Called after each event is queued, e.g. to repaint the window.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Time since the keyboard or the mouse was last used, `None` if the system does not
/// tell. Decides, together with speech, whether the user is away (ADR-0017).
pub type InputIdle = fn() -> Option<Duration>;

/// A welcomed session, kept alive across lost connections.
pub struct Link {
    /// Of the first connection; later ones come as [`Event::Reconnected`].
    pub welcome: Welcome,
    conn: Arc<Mutex<Connection>>,
    /// The user's own, not what the server says it is.
    pub identity: PublicKey,
    /// The server certificate's fingerprint, to remember on first use.
    pub fingerprint: Fingerprint,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    /// Microseconds; 0 before the first answered ping.
    control_rtt: Arc<AtomicU64>,
    /// For the audio encoder.
    pub outgoing: tokio::sync::mpsc::Sender<Outgoing>,
    /// For the audio playout; taken by the first [`crate::audio::Audio`].
    pub incoming: Option<Receiver<Incoming>>,
    pub events: Receiver<Event>,
    task: tokio::task::JoinHandle<()>,
    nickname: Arc<Mutex<String>>,
}

/// From the UI to the network task.
enum Command {
    Ask(Request),
    /// Encrypted only when it is sent: for whoever is there then.
    Say(ChatTarget, String),
}

/// As whom to connect.
pub struct Who {
    pub nickname: String,
    pub key: Arc<ClientKey>,
    /// Of the server; empty unless it asked for one.
    pub password: Password,
}

/// Where and as whom to connect.
struct Target {
    address: String,
    trust: Trust,
    who: Who,
    /// The current one: it may change while connected.
    nickname: Arc<Mutex<String>>,
}

/// A connection past `Welcome`.
struct Dialed {
    conn: Connection,
    fingerprint: Fingerprint,
    send: SendStream,
    recv: RecvStream,
    welcome: Welcome,
    sealer: Sealer,
}

impl Target {
    async fn dial(&self) -> anyhow::Result<Dialed> {
        let (_, conn, fingerprint) = reach(&self.address, self.trust).await?;
        let nickname = self.nickname.lock().expect("nickname lock").clone();
        // New keys for every connection: with the old ones gone nobody opens what was said.
        let sealer = Sealer::new(&self.who.key, &fingerprint)?;
        let welcome = teamsay_transport::control::hello_with(
            &conn,
            &nickname,
            &self.who.key,
            &self.who.password,
            sealer.card(),
        )
        .await;
        let (send, recv, welcome) = match welcome {
            Ok(v) => v,
            // The server closes at once, whatever was being said.
            Err(e) => match conn.close_reason().as_ref().and_then(deliberate) {
                Some(why) if why.is::<NoLobby>() => return Err(why),
                _ => return Err(e.into()),
            },
        };
        Ok(Dialed {
            conn,
            fingerprint,
            send,
            recv,
            welcome,
            sealer,
        })
    }
}

impl Link {
    /// Resolves `address` (`host:port`, port 7443 if omitted), connects trusting the
    /// server certificate as `trust` says, introduces the user and proves its
    /// identity. Runs on a Tokio runtime. A failure here is returned, not
    /// retried (`PasswordNeeded` calls for another `password`); reconnects accept only the certificate seen now.
    pub async fn connect(
        address: &str,
        trust: Trust,
        who: Who,
        stats: Arc<Stats>,
        input_idle: InputIdle,
        wake: Wake,
    ) -> anyhow::Result<Self> {
        let identity = who.key.public_key();
        let nickname = Arc::new(Mutex::new(who.nickname.clone()));
        let mut target = Target {
            address: address.to_owned(),
            nickname: Arc::clone(&nickname),
            trust,
            who,
        };
        let first = target.dial().await?;
        target.trust = Trust::Pinned(first.fingerprint);
        // The server remembers who gave the right one.
        target.who.password = Password::default();

        let (commands, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (outgoing, out_rx) = tokio::sync::mpsc::channel(64);
        let (in_tx, in_rx) = std::sync::mpsc::sync_channel(256);
        let (ev_tx, events) = std::sync::mpsc::channel();
        let control_rtt = Arc::new(AtomicU64::new(0));
        let conn = Arc::new(Mutex::new(first.conn.clone()));
        let (welcome, fingerprint) = (first.welcome.clone(), first.fingerprint);
        let driver = Driver {
            target,
            conn: Arc::clone(&conn),
            control_rtt: Arc::clone(&control_rtt),
            commands: cmd_rx,
            outgoing: out_rx,
            incoming: in_tx,
            events: ev_tx,
            stats,
            input_idle,
            active_sent: None,
            wake,
            me: welcome.user_id,
            channel: None,
            state: (false, false),
        };
        Ok(Self {
            welcome,
            conn,
            identity,
            fingerprint,
            commands,
            control_rtt,
            outgoing,
            incoming: Some(in_rx),
            events,
            task: tokio::spawn(driver.run(first)),
            nickname,
        })
    }

    /// The current connection, or the last one while reconnecting.
    pub fn conn(&self) -> Connection {
        self.conn.lock().expect("connection lock").clone()
    }

    /// The server knows the user by this nickname now; so do later connections.
    pub fn renamed(&self, to: &str) {
        to.clone_into(&mut self.nickname.lock().expect("nickname lock"));
    }

    pub fn send(&self, request: Request) {
        let _ = self.commands.send(Command::Ask(request));
    }

    /// Writes to the channel or to everybody, encrypted for each of them.
    pub fn say(&self, target: ChatTarget, text: String) {
        let _ = self.commands.send(Command::Say(target, text));
    }

    /// Round trip of the last ping on the control stream, server handling included
    /// (`conn().rtt()` is the network alone).
    pub fn control_rtt(&self) -> Option<Duration> {
        match self.control_rtt.load(Ordering::Relaxed) {
            0 => None,
            us => Some(Duration::from_micros(us)),
        }
    }

    pub fn disconnect(self) {
        self.task.abort();
        self.conn().close(0u32.into(), b"bye");
    }
}

/// Connects to the server at `address`; with the id of a lobby after it, to that lobby.
pub(crate) async fn reach(
    address: &str,
    trust: Trust,
) -> anyhow::Result<(Endpoint, Connection, Fingerprint)> {
    let addr = resolve(address).await?;
    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    // A new socket each time: the network interface may have changed.
    let endpoint = teamsay_transport::client_endpoint(bind)?;
    let (server, id) = lobby::split_address(address);
    let host = server.rsplit_once(':').map_or(server, |(h, _)| h);
    let name = id.map_or_else(|| host.to_owned(), |id| lobby::server_name(&id));
    let (conn, fingerprint) =
        teamsay_transport::connect_trusting(&endpoint, addr, &name, trust).await?;
    Ok((endpoint, conn, fingerprint))
}

/// `address` in the one form it is remembered in: with the default port if it has none, in
/// lower case, and with the id of the lobby if it is one.
pub fn server_key(address: &str) -> String {
    match lobby::split_address(address) {
        (_, None) => certificate_key(address),
        (_, Some(id)) => format!("{}:{id}", certificate_key(address)),
    }
}

/// The key under which the certificate of the server is remembered; the lobbies of one server
/// share it.
pub fn certificate_key(address: &str) -> String {
    let (address, _) = lobby::split_address(address);
    let with_port = if address.parse::<SocketAddr>().is_ok() || has_port(address) {
        address.to_owned()
    } else if address.contains(':') && !address.starts_with('[') {
        // Bare IPv6 address.
        format!("[{address}]:{}", teamsay_transport::DEFAULT_PORT)
    } else {
        format!("{address}:{}", teamsay_transport::DEFAULT_PORT)
    };
    with_port.to_lowercase()
}

async fn resolve(address: &str) -> anyhow::Result<SocketAddr> {
    let with_port = certificate_key(address);
    tokio::net::lookup_host(&with_port)
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("address {} not found", address.trim()))
}

/// `host:port` with a numeric port (a bare IPv6 address has colons but no port).
fn has_port(s: &str) -> bool {
    s.rsplit_once(':')
        .is_some_and(|(h, p)| !h.contains(':') && p.parse::<u16>().is_ok())
}

/// Why one connection ended.
enum End {
    /// The [`Link`] was dropped.
    Stopped,
    Lost(String),
    /// The server ended the session on purpose; do not come back.
    Final(anyhow::Error),
}

/// The task behind a [`Link`].
struct Driver {
    target: Target,
    conn: Arc<Mutex<Connection>>,
    control_rtt: Arc<AtomicU64>,
    commands: tokio::sync::mpsc::UnboundedReceiver<Command>,
    outgoing: tokio::sync::mpsc::Receiver<Outgoing>,
    incoming: std::sync::mpsc::SyncSender<Incoming>,
    events: std::sync::mpsc::Sender<Event>,
    stats: Arc<Stats>,
    input_idle: InputIdle,
    active_sent: Option<Instant>,
    wake: Wake,
    me: u32,
    /// The user's channel, to return to after a reconnect.
    channel: Option<u32>,
    /// Muted, deafened: likewise.
    state: (bool, bool),
}

impl Driver {
    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
        (self.wake)();
    }

    async fn run(mut self, first: Dialed) {
        self.channel = own_channel(&first.welcome);
        let mut dialed = first;
        let mut requests = Vec::new();
        let mut attempt = 0;
        loop {
            let started = Instant::now();
            let mut reason = match self.session(dialed, std::mem::take(&mut requests)).await {
                End::Stopped => return,
                End::Final(e) => return self.emit(Event::Closed(e)),
                End::Lost(reason) => reason,
            };
            if started.elapsed() >= STABLE_AFTER {
                attempt = 0;
            }
            dialed = loop {
                attempt += 1;
                self.emit(Event::Reconnecting { attempt, reason });
                match self.redial(attempt).await {
                    None => return,
                    Some(Ok(d)) => break d,
                    Some(Err(e)) if is_final(&e) => return self.emit(Event::Closed(e)),
                    Some(Err(e)) => reason = format!("{e:#}"),
                }
            };
            *self.conn.lock().expect("connection lock") = dialed.conn.clone();
            self.control_rtt.store(0, Ordering::Relaxed);
            self.me = dialed.welcome.user_id;
            if self.state != (false, false) {
                let (muted, deafened) = self.state;
                requests.push(Request::SetState { muted, deafened });
            }
            if let Some(channel) = self.channel
                && own_channel(&dialed.welcome) != Some(channel)
                && dialed.welcome.channels.iter().any(|c| c.id == channel)
            {
                requests.push(Request::Join { channel });
            }
            self.emit(Event::Reconnected(dialed.welcome.clone()));
        }
    }

    /// Waits for the backoff and connects. Meanwhile voice is dropped and requests
    /// are remembered or refused. `None` if the [`Link`] was dropped.
    async fn redial(&mut self, attempt: u32) -> Option<anyhow::Result<Dialed>> {
        let Self {
            target,
            commands,
            outgoing,
            events,
            wake,
            channel,
            state,
            ..
        } = self;
        let dial = async {
            tokio::time::sleep(backoff(attempt, random())).await;
            target.dial().await
        };
        tokio::pin!(dial);
        loop {
            tokio::select! {
                r = &mut dial => return Some(r),
                Some(_) = outgoing.recv() => {}
                c = commands.recv() => match c? {
                    Command::Ask(Request::Join { channel: c }) => *channel = Some(c),
                    Command::Ask(Request::SetState { muted, deafened }) => {
                        *state = (muted, deafened);
                    }
                    // The next Welcome is a snapshot.
                    Command::Ask(Request::Snapshot) => {}
                    command => {
                        let request = match command {
                            Command::Ask(request) => request,
                            Command::Say(target, _) => unsent(target),
                        };
                        let error = RequestError::Disconnected;
                        let _ = events.send(Event::RequestFailed { request, error });
                        wake();
                    }
                },
            }
        }
    }

    /// Runs one connection until it ends. `requests` are sent first.
    async fn session(&mut self, dialed: Dialed, requests: Vec<Request>) -> End {
        let Dialed {
            conn,
            mut send,
            recv,
            welcome,
            sealer,
            ..
        } = dialed;
        let mut vault = Vault::new(sealer, welcome.user_id, &welcome.users);
        // Frame reads are not cancel-safe: a separate task owns the receive half.
        let (ctl_tx, mut ctl_rx) = tokio::sync::mpsc::channel::<Result<ServerMsg, String>>(64);
        let reader = AbortOnDrop(tokio::spawn(read_control(recv, ctl_tx)));
        let mut control = ControlState::new(welcome.revision);

        let mut buf = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
        let mut sealed = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
        // Control messages to send after this turn.
        let mut frame = Vec::new();
        for r in requests {
            control.request(r).encode_frame(&mut frame);
        }
        // Back in the user's channel first: nobody else may hear what is said now.
        let mut hold_voice = control.joining();
        let mut ticker = tokio::time::interval(PING_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let end = loop {
            if !frame.is_empty() {
                if let Err(e) = write_frames(&mut send, &frame).await {
                    break End::Lost(e.to_string());
                }
                frame.clear();
            }
            if let Some(m) = vault.new_key(Instant::now()) {
                m.encode_frame(&mut frame);
                continue;
            }
            let due = vault.due(Instant::now());
            tokio::select! {
                () = until(due) => {}
                f = self.outgoing.recv() => {
                    let Some(f) = f else { break End::Stopped };
                    if hold_voice {
                        continue;
                    }
                    let head = FrameHead {
                        epoch: f.epoch,
                        sequence: f.sequence,
                        timestamp: f.timestamp,
                    };
                    // Nobody is there to hear it.
                    if !vault.seal(head, &f.payload, &mut sealed) {
                        continue;
                    }
                    ClientVoice {
                        stream_epoch: f.epoch,
                        sequence: f.sequence,
                        timestamp: f.timestamp,
                        payload: &sealed,
                    }
                    .encode(&mut buf);
                    // Unreliable: a full send buffer drops the frame like a lost packet.
                    let _ = conn.send_datagram(Bytes::copy_from_slice(&buf));
                }
                d = conn.read_datagram() => {
                    let d = match d {
                        Ok(d) => d,
                        Err(e) => break End::Lost(e.to_string()),
                    };
                    let Ok(v) = ServerVoice::decode(&d) else { continue };
                    let Some(frame) = vault.open(&v) else { continue };
                    let voice = Incoming {
                        sender: v.sender_id,
                        epoch: v.stream_epoch,
                        sequence: v.sequence,
                        payload: frame.into(),
                        came: Instant::now(),
                    };
                    // Playout behind or not running: drop, the jitter buffer conceals it.
                    if self.incoming.try_send(voice).is_err() {
                        self.stats.incoming_dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                m = ctl_rx.recv() => {
                    let m = match m {
                        Some(Ok(m)) => m,
                        Some(Err(e)) => break End::Lost(e),
                        None => break End::Lost("control stream closed".into()),
                    };
                    let m = match m {
                        ServerMsg::Chat { from, target, counter, body, key } => {
                            self.emit(match vault.read(from, target, counter, &body, &key) {
                                Some(text) => Event::Chat { from, target, text },
                                None => Event::ChatLost { from, target },
                            });
                            continue;
                        }
                        ServerMsg::VoiceKey { from, counter, id, key } => {
                            vault.take(from, counter, id, &key);
                            continue;
                        }
                        m => m,
                    };
                    let o = match control.receive(m, Instant::now()) {
                        Ok(o) => o,
                        Err(e) => break End::Lost(e),
                    };
                    hold_voice = hold_voice && control.joining();
                    if let Some(rtt) = control.rtt() {
                        let us = u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX);
                        self.control_rtt.store(us.max(1), Ordering::Relaxed);
                    }
                    if let Some(m) = o.send {
                        m.encode_frame(&mut frame);
                    }
                    if let Some(e) = o.event {
                        match &e {
                            Event::State(e) => vault.apply(e),
                            Event::Snapshot(s) => vault.replace(&s.users),
                            _ => {}
                        }
                        self.note_channel(&e);
                        self.emit(e);
                    }
                }
                c = self.commands.recv() => {
                    let Some(c) = c else { break End::Stopped };
                    let request = match c {
                        Command::Ask(request) => request,
                        Command::Say(target, text) => match vault.write(target, &text) {
                            Some(request) => request,
                            None => {
                                self.emit(Event::RequestFailed {
                                    request: unsent(target),
                                    error: RequestError::Refused(ErrorCode::InvalidText),
                                });
                                continue;
                            }
                        },
                    };
                    if let Request::SetState { muted, deafened } = request {
                        self.state = (muted, deafened);
                    }
                    control.request(request).encode_frame(&mut frame);
                }
                _ = ticker.tick() => match control.tick(Instant::now()) {
                    Ok(due) => {
                        due.iter().for_each(|m| m.encode_frame(&mut frame));
                        if self.active_due() {
                            ClientMsg::Active.encode_frame(&mut frame);
                        }
                    }
                    Err(e) => break End::Lost(e),
                },
            }
        };
        drop(reader);
        // Read before closing from this side, which would hide the server's reason.
        let ended = conn.close_reason().as_ref().and_then(deliberate);
        conn.close(0u32.into(), b"bye");
        for request in control.unanswered() {
            match request {
                // Tried again after the reconnect.
                Request::Join { channel } => self.channel = Some(channel),
                Request::SetState { .. } | Request::Snapshot => {}
                request => self.emit(Event::RequestFailed {
                    request,
                    error: RequestError::Disconnected,
                }),
            }
        }
        ended.map_or(end, End::Final)
    }

    /// Whether to tell the server now that the user is not away.
    fn active_due(&mut self) -> bool {
        if self
            .active_sent
            .is_some_and(|t| t.elapsed() < ACTIVE_INTERVAL)
        {
            return false;
        }
        // Asked once per `PING_INTERVAL`; what happened since is recent enough.
        let here = self.stats.spoke.swap(false, Ordering::Relaxed)
            || (self.input_idle)().is_some_and(|idle| idle <= ACTIVE_INTERVAL);
        if here {
            self.active_sent = Some(Instant::now());
        }
        here
    }

    fn note_channel(&mut self, e: &Event) {
        match e {
            Event::State(StateEvent::UserMoved { user, channel }) if *user == self.me => {
                self.channel = Some(*channel);
            }
            Event::Snapshot(s) => {
                if let Some(u) = s.users.iter().find(|u| u.id == self.me) {
                    self.channel = Some(u.channel);
                }
            }
            _ => {}
        }
    }
}

/// Stands for a message that was not sent.
fn unsent(target: ChatTarget) -> Request {
    Request::Chat {
        target,
        counter: 0,
        body: Vec::new(),
        keys: Vec::new(),
    }
}

async fn until(when: Option<Instant>) {
    match when {
        Some(when) => tokio::time::sleep_until(when.into()).await,
        None => std::future::pending().await,
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Set if the server closed the connection for a reason that forbids reconnecting.
fn deliberate(e: &ConnectionError) -> Option<anyhow::Error> {
    let ConnectionError::ApplicationClosed(c) = e else {
        return None;
    };
    let code = u32::try_from(c.error_code.into_inner()).ok()?;
    match code {
        CLOSE_REPLACED => Some(Replaced.into()),
        CLOSE_KICKED | CLOSE_BANNED => {
            let reason = String::from_utf8_lossy(&c.reason);
            let removed = Removed {
                banned: code == CLOSE_BANNED,
                // From the network: nothing that could disturb the display.
                reason: reason
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_REASON_CHARS)
                    .collect(),
            };
            Some(removed.into())
        }
        CLOSE_NO_LOBBY => Some(NoLobby.into()),
        _ => None,
    }
}

fn own_channel(w: &Welcome) -> Option<u32> {
    w.users
        .iter()
        .find(|u| u.id == w.user_id)
        .map(|u| u.channel)
}

/// Failures that trying again cannot fix, or must not (a changed certificate).
fn is_final(e: &anyhow::Error) -> bool {
    if e.is::<NoLobby>() {
        return true;
    }
    match e.downcast_ref::<TransportError>() {
        Some(TransportError::CertificateChanged { .. }) => true,
        Some(TransportError::Refused(r)) => !matches!(
            r,
            RefuseReason::ServerFull | RefuseReason::ServerError | RefuseReason::Timeout
        ),
        _ => false,
    }
}

/// Exponential with a cap; `random` (0..=1) spreads clients over the second half of
/// the delay so that they do not all return to a restarted server at once.
fn backoff(attempt: u32, random: f64) -> Duration {
    let factor = 1 << attempt.saturating_sub(1).min(10);
    let full = (BACKOFF_FIRST * factor).min(BACKOFF_MAX);
    full.mul_f64(0.5 + 0.5 * random.clamp(0.0, 1.0))
}

fn random() -> f64 {
    teamsay_transport::auth::nonce().map_or(1.0, |n| {
        f64::from(u16::from_be_bytes([n[0], n[1]])) / f64::from(u16::MAX)
    })
}

async fn read_control(
    mut recv: RecvStream,
    out: tokio::sync::mpsc::Sender<Result<ServerMsg, String>>,
) {
    let mut body = Vec::new();
    loop {
        let r = match read_frame(&mut recv, &mut body).await {
            Ok(true) => ServerMsg::decode(&body).map_err(|e| e.to_string()),
            Ok(false) => Err("server closed the control stream".into()),
            Err(e) => Err(e.to_string()),
        };
        let stop = r.is_err();
        if out.send(r).await.is_err() || stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_keys_are_normalised() {
        assert_eq!(server_key(" Example.ORG "), "example.org:7443");
        assert_eq!(server_key("example.org:7443"), "example.org:7443");
        assert_eq!(server_key("10.0.0.1:9000"), "10.0.0.1:9000");
        assert_eq!(server_key("::1"), "[::1]:7443");
        assert_eq!(server_key("[::1]:7443"), "[::1]:7443");
        // The lobbies of a server have one certificate.
        let lobby = " Teamsay.Global:K7F3Q2";
        assert_eq!(server_key(lobby), "teamsay.global:7443:k7f3q2");
        assert_eq!(certificate_key(lobby), "teamsay.global:7443");
        assert_eq!(certificate_key("10.0.0.1:9000:k7f3q2"), "10.0.0.1:9000");
    }

    #[test]
    fn detects_ports() {
        assert!(has_port("example.org:7443"));
        assert!(has_port("10.0.0.1:1"));
        assert!(!has_port("example.org"));
        assert!(!has_port("::1"));
        assert!(!has_port("host:abc"));
    }

    #[test]
    fn backoff_grows_to_a_cap_and_is_spread() {
        assert_eq!(backoff(1, 1.0), Duration::from_millis(500));
        assert_eq!(backoff(1, 0.0), Duration::from_millis(250));
        assert_eq!(backoff(2, 1.0), Duration::from_secs(1));
        assert_eq!(backoff(4, 1.0), BACKOFF_MAX);
        assert_eq!(backoff(u32::MAX, 1.0), BACKOFF_MAX);
        assert!((0.0..=1.0).contains(&random()));
    }

    #[test]
    fn only_hopeless_failures_are_final() {
        let refused = |r| is_final(&TransportError::Refused(r).into());
        assert!(refused(RefuseReason::NicknameTaken));
        assert!(refused(RefuseReason::VersionMismatch));
        assert!(refused(RefuseReason::Banned { until: 0 }));
        assert!(refused(RefuseReason::PasswordNeeded));
        assert!(!refused(RefuseReason::ServerFull));
        assert!(!is_final(&TransportError::HandshakeTimeout.into()));
        assert!(!is_final(&anyhow::anyhow!("address not found")));
        let fp: Fingerprint = "ab".repeat(32).parse().unwrap();
        assert!(is_final(
            &TransportError::CertificateChanged {
                expected: fp,
                presented: fp,
            }
            .into()
        ));
    }
}
