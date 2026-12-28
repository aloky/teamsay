//! Voice relay with channels (PRD §7.1, ADR-0005).
//!
//! A connection becomes a user after the control handshake: the client opens a
//! bidirectional stream and sends `Hello` with a nickname and its public key, the
//! server sends a `Challenge`, the client signs it (bound to this TLS session), and
//! the server answers `Welcome` with every channel and user (ADR-0009). The public
//! key maps to a persistent user id in the database. From then on the server sends
//! events as users join, leave, move, mute or chat. A new session of a user who is
//! already online replaces the old one (reconnects after a dead connection).
//!
//! Each request is answered with a `Reply`: ok or an error code. State events carry a
//! server-wide revision, so a client can tell that it missed one and ask for a
//! snapshot (ADR-0011).
//!
//! Each valid voice datagram is re-encoded once with the sender's user id and sent,
//! without decoding the audio, to the other users of the sender's channel who are
//! not deafened. Voice from muted users and from connections without `Welcome` is
//! dropped.
//!
//! Voice and chat are encrypted from client to client (ADR-0031): the server hands on the
//! keys, each wrapped for one receiver, and cannot open them.
//!
//! Channels, roles and bans live in the database; users whose role allows it change
//! them with requests (ADR-0013, ADR-0014). So does the password of the server.
//!
//! In an AFK channel no voice is relayed. Who has not been active for as long as it says
//! is moved to it. Whoever gave a channel's password once is let in again until it changes
//! (ADR-0017).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::channel::Password;
use teamsay_protocol::control::upkeep::{Ask, Faces, Renamed};
use teamsay_protocol::control::{
    CONTROL_VERSION, Channel, ChatTarget, ClientMsg, ErrorCode, LeaveCause, MAX_CHAT_BODY,
    PublicKey, RefuseReason, Request, SealCard, ServerMsg, Snapshot, StateEvent, User, WrappedKey,
    hello_version, validate_nickname,
};
use teamsay_protocol::moderation::{Permission, RoleId, Roles};
use teamsay_protocol::voice::ClientVoice;
use teamsay_transport::auth;
use teamsay_transport::control::{read_frame, write_frames};
use teamsay_transport::quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream};
use teamsay_transport::{CLOSE_BANNED, CLOSE_KICKED};

use crate::store::{Login, Store, StoreError};
use crate::upkeep::Upkeep;

/// Time a new connection has to open the control stream and authenticate.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Control frames queued for one user before the server gives up on it.
/// Everybody in a channel sends a new key when somebody comes or goes.
const CONTROL_QUEUE: usize = 1024;
/// Pings answered per user per second, apart from the request limit so that a burst
/// of requests cannot make the server look dead. The rest are ignored.
const MAX_PINGS_PER_SEC: u32 = 5;
const MAX_UPKEEP_PER_SEC: u32 = 3;
/// Nicknames taken per user per second; everybody is told about each.
const MAX_NAMES_PER_SEC: u32 = 1;
/// The same for characters.
const MAX_FACES_PER_SEC: u32 = 1;
/// New voice keys per user per second. Clients keep well below that; one that is ignored
/// leaves its user unheard.
const MAX_VOICE_KEYS_PER_SEC: u32 = 20;
/// Passwords tried per user per second: checking one is slow on purpose.
const MAX_PASSWORDS_PER_SEC: u32 = 1;
/// Before the answer to a wrong server password.
const WRONG_PASSWORD_DELAY: Duration = Duration::from_millis(500);
/// How often to look for people who are away.
const IDLE_CHECK: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Connections beyond this are refused (PRD §13: 100 for the MVP).
    pub max_peers: usize,
    /// Voice datagrams accepted per user per second; the rest are dropped.
    /// Nominal rate is 50 (20 ms frames).
    pub max_packets_per_sec: u32,
    /// Requests accepted per user per second; the rest get `RateLimited`.
    pub max_control_per_sec: u32,
    pub server_name: String,
    /// Channels of a new server, in display order. Ignored once the database has any.
    /// New users join the first.
    pub channels: Vec<String>,
    pub upkeep: Upkeep,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            max_peers: 100,
            max_packets_per_sec: 100,
            max_control_per_sec: 20,
            server_name: "TeamSay".into(),
            channels: vec!["Lobby".into()],
            upkeep: Upkeep::default(),
        }
    }
}

/// Who has proved to be whom.
struct Introduced {
    nickname: String,
    key: PublicKey,
    card: SealCard,
    password: Password,
}

struct Member {
    user: User,
    /// Tells this session apart from a later one of the same user.
    session: u64,
    conn: Connection,
    /// When the user last asked for something or was reported active by the client.
    active: Instant,
    /// Encoded control frames for this user's writer task.
    tx: tokio::sync::mpsc::Sender<Bytes>,
}

impl Member {
    /// Queues a frame; a user whose queue is full is too slow and is disconnected.
    fn send(&self, frame: &Bytes) {
        if self.tx.try_send(frame.clone()).is_err() {
            self.conn.close(0u32.into(), b"control queue full");
        }
    }
}

/// Everyone online and the revision of that state, under one lock so that every
/// client sees the same events in the same order.
#[derive(Default)]
struct Members {
    roles: Roles,
    /// In display order, never empty.
    channels: Vec<Channel>,
    by_id: HashMap<u32, Member>,
    /// The server has a password.
    locked: bool,
    /// Channel and user: who has given its password, or was in it when it was set.
    admitted: HashSet<(u32, u32)>,
    /// Characters chosen by users since the start, also of those who have left. The programs
    /// know them and tell them again (ADR-0026).
    faces: HashMap<u32, u32>,
    /// Nobody comes in any more.
    shut: bool,
    /// Revision of the last state event.
    revision: u64,
}

impl Members {
    /// Sends the next state event to everyone in `by_id`.
    fn announce(&mut self, event: StateEvent) {
        self.revision += 1;
        let f = frame(&ServerMsg::Event {
            revision: self.revision,
            event,
        });
        for m in self.by_id.values() {
            m.send(&f);
        }
    }

    fn snapshot(&self) -> Snapshot {
        let mut users: Vec<User> = self.by_id.values().map(|m| m.user.clone()).collect();
        users.sort_by_key(|u| u.id);
        Snapshot {
            revision: self.revision,
            locked: self.locked,
            roles: self.roles.clone(),
            channels: self.channels.clone(),
            users,
        }
    }

    /// Applies an administrative change already in the database and announces it.
    fn change(&mut self, event: StateEvent) {
        match &event {
            StateEvent::ChannelCreated(c) => self.channels.push(c.clone()),
            StateEvent::ChannelChanged(new) => {
                if let Some(c) = self.channels.iter_mut().find(|c| c.id == new.id) {
                    c.clone_from(new);
                }
            }
            StateEvent::ChannelMoved { channel, to } => {
                if let Some(from) = self.channels.iter().position(|c| c.id == *channel) {
                    let c = self.channels.remove(from);
                    self.channels.insert(usize::from(*to), c);
                }
            }
            StateEvent::ChannelDeleted { channel } => {
                self.admitted.retain(|(c, _)| c != channel);
                self.channels.retain(|c| c.id != *channel);
                self.move_out(|_, m| m.user.channel == *channel);
            }
            StateEvent::ServerLocked { locked } => self.locked = *locked,
            StateEvent::RolesChanged(roles) => self.roles.clone_from(roles),
            // Clients know only who is online.
            StateEvent::UserRole { user, role } => match self.by_id.get_mut(user) {
                Some(m) => m.user.role = *role,
                None => return,
            },
            StateEvent::UserServerMuted { user, muted } => match self.by_id.get_mut(user) {
                Some(m) => m.user.server_muted = *muted,
                None => return,
            },
            StateEvent::UserJoined(_)
            | StateEvent::UserLeft { .. }
            | StateEvent::UserMoved { .. }
            | StateEvent::UserState { .. } => unreachable!("not administrative"),
        }
        self.announce(event);
    }

    /// Somebody but `me` is called so, whatever the case.
    fn has_name(&self, nickname: &str, me: u32) -> bool {
        let lower = nickname.to_lowercase();
        let mut others = self.by_id.iter().filter(|(id, _)| **id != me);
        others.any(|(_, m)| m.user.nickname.to_lowercase() == lower)
    }

    fn channel(&self, id: u32) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    fn is_full(&self, c: &Channel) -> bool {
        let people = self.by_id.values().filter(|m| m.user.channel == c.id);
        c.settings.is_full(people.count())
    }

    /// The password of `channel` is new: only who is inside stays admitted.
    fn admit_only_those_inside(&mut self, channel: u32) {
        self.admitted.retain(|(c, _)| *c != channel);
        let inside = self.by_id.values().filter(|m| m.user.channel == channel);
        self.admitted.extend(inside.map(|m| (channel, m.user.id)));
    }

    /// Whether the role may enter, whatever the password and the limit say.
    fn has_access(&self, role: RoleId, c: &Channel) -> bool {
        let listed = |roles: &Vec<RoleId>| roles.contains(&role);
        c.settings.access.as_ref().is_none_or(listed)
            || self.roles.can(role, Permission::ChannelEdit)
    }

    /// Where a user of this role without a channel goes: the first with room that is not for
    /// being away, or else at least one that everyone may enter; there always is one.
    fn entrance(&self, role: RoleId) -> u32 {
        let open = || {
            let free = |c: &&Channel| !c.locked && self.has_access(role, c);
            self.channels.iter().filter(free)
        };
        let usual = || open().filter(|c| !c.settings.afk);
        usual()
            .find(|c| !self.is_full(c))
            .or_else(|| usual().next())
            .or_else(|| open().next())
            .unwrap_or(&self.channels[0])
            .id
    }

    /// Moves those for whom `gone` holds to where newcomers go.
    fn move_out(&mut self, gone: impl Fn(&Self, &Member) -> bool) {
        let mut users: Vec<u32> = self
            .by_id
            .iter()
            .filter(|(_, m)| gone(self, m))
            .map(|(&id, _)| id)
            .collect();
        users.sort_unstable();
        for user in users {
            let role = self.by_id[&user].user.role;
            let channel = self.entrance(role);
            if let Some(m) = self.by_id.get_mut(&user) {
                m.user.channel = channel;
                self.announce(StateEvent::UserMoved { user, channel });
            }
        }
    }

    /// Nobody stays in a channel that is no longer for their role.
    fn enforce_access(&mut self) {
        self.move_out(|all, m| {
            let mine = all.channel(m.user.channel);
            mine.is_some_and(|c| !all.has_access(m.user.role, c))
        });
    }

    /// Moves everyone who is away at `now` to the first AFK channel that wants them.
    fn move_away(&mut self, now: Instant) {
        let Some(place) = self
            .channels
            .iter()
            .find(|c| c.settings.afk && c.settings.idle_minutes != 0)
        else {
            return;
        };
        let afk = place.id;
        let after = Duration::from_secs(u64::from(place.settings.idle_minutes) * 60);
        let mut away: Vec<u32> = self
            .by_id
            .iter()
            .filter(|(_, m)| now.saturating_duration_since(m.active) >= after)
            .filter(|(_, m)| self.channel(m.user.channel).is_none_or(|c| !c.settings.afk))
            .filter(|(_, m)| self.has_access(m.user.role, place))
            .map(|(&id, _)| id)
            .collect();
        away.sort_unstable();
        for user in away {
            if let Some(m) = self.by_id.get_mut(&user) {
                m.user.channel = afk;
                tracing::info!(user, "away, moved to the AFK channel");
                self.announce(StateEvent::UserMoved { user, channel: afk });
            }
        }
    }

    fn is_current(&self, id: u32, session: u64) -> bool {
        self.by_id.get(&id).is_some_and(|m| m.session == session)
    }
}

/// What an administrative request came to.
enum Done {
    /// In this order.
    Changed(Vec<StateEvent>),
    /// The user is to be disconnected with this reason.
    Removed {
        user: u32,
        cause: LeaveCause,
        reason: String,
    },
    /// Only for who asked.
    Answer(ServerMsg),
}

pub struct Relay {
    cfg: RelayConfig,
    members: RwLock<Members>,
    /// Connections accepted or in handshake; bounds work before a user is registered.
    active: AtomicUsize,
    next_session: AtomicU64,
    store: Arc<Mutex<Store>>,
    /// One login or administrative change at a time, so that the database and `members`
    /// change in the same order: nobody enters with a role, mute or ban read just
    /// before it changed.
    admin: tokio::sync::Mutex<()>,
}

impl Relay {
    /// Panics if `cfg.channels` is empty.
    pub fn new(cfg: RelayConfig, mut store: Store) -> Result<Arc<Self>, StoreError> {
        assert!(!cfg.channels.is_empty(), "at least one channel");
        let members = Members {
            channels: store.channels_or_init(&cfg.channels)?,
            locked: store.has_password()?,
            roles: store.roles()?,
            ..Members::default()
        };
        Ok(Arc::new(Self {
            cfg,
            members: RwLock::new(members),
            active: AtomicUsize::new(0),
            next_session: AtomicU64::new(1),
            store: Arc::new(Mutex::new(store)),
            admin: tokio::sync::Mutex::new(()),
        }))
    }

    /// Registered users, i.e. connections past `Welcome`.
    pub fn peer_count(&self) -> usize {
        self.members.read().expect("members lock").by_id.len()
    }

    pub fn server_name(&self) -> &str {
        &self.cfg.server_name
    }

    pub fn channel_names(&self) -> Vec<String> {
        let members = self.members.read().expect("members lock");
        members
            .channels
            .iter()
            .map(|c| c.settings.name.clone())
            .collect()
    }

    /// Accepts connections until the endpoint is closed.
    pub async fn serve(self: Arc<Self>, endpoint: Endpoint) {
        let mut idle_check = tokio::time::interval(IDLE_CHECK);
        idle_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let incoming = tokio::select! {
                i = endpoint.accept() => i,
                _ = idle_check.tick() => {
                    self.tidy();
                    continue;
                }
            };
            let Some(incoming) = incoming else {
                return;
            };
            if self.active.fetch_add(1, Ordering::AcqRel) >= self.cfg.max_peers {
                self.active.fetch_sub(1, Ordering::AcqRel);
                tracing::warn!(remote = %incoming.remote_address(), "server full, refusing");
                incoming.refuse();
                continue;
            }
            let relay = Arc::clone(&self);
            tokio::spawn(async move {
                relay.handle(incoming).await;
                relay.active.fetch_sub(1, Ordering::AcqRel);
            });
        }
    }

    /// Moves who is away; for those who accept connections themselves instead of [`Self::serve`].
    pub fn tidy(&self) {
        let mut members = self.members.write().expect("members lock");
        members.move_away(Instant::now());
    }

    /// The server has a password.
    pub fn locked(&self) -> bool {
        self.members.read().expect("members lock").locked
    }

    /// Disconnects everybody with this code; nobody comes in after that.
    pub fn close(&self, code: u32) {
        let mut members = self.members.write().expect("members lock");
        members.shut = true;
        for m in members.by_id.values() {
            m.conn.close(code.into(), b"");
        }
    }

    async fn handle(self: &Arc<Self>, incoming: Incoming) {
        let remote = incoming.remote_address();
        let conn = match teamsay_transport::accept(incoming).await {
            Ok(c) => c,
            Err(e) => {
                tracing::info!(%remote, error = %e, "handshake failed");
                return;
            }
        };
        self.attend(conn).await;
    }

    /// Serves one connection until it ends.
    pub async fn attend(self: &Arc<Self>, conn: Connection) {
        let remote = conn.remote_address();
        let (send, mut recv, who) = match self.handshake(&conn).await {
            Ok(v) => v,
            Err((send, reason)) => {
                tracing::info!(%remote, ?reason, "refused");
                if let Some(send) = send {
                    refuse(send, reason).await;
                }
                conn.close(1u32.into(), b"refused");
                return;
            }
        };
        let Introduced {
            nickname,
            key,
            card,
            password,
        } = who;
        let entering = self.admin.lock().await;
        let store = Arc::clone(&self.store);
        let login = tokio::task::spawn_blocking(move || {
            store
                .lock()
                .expect("store lock")
                .login_with(&key, &nickname, &password)
                .map(|login| (login, nickname))
        })
        .await;
        let (login, nickname) = match login {
            Ok(Ok(v)) => v,
            Ok(Err(StoreError::Banned { until })) => {
                drop(entering);
                tracing::info!(%remote, key = %auth::short_id(&key), until, "banned, refused");
                refuse(send, RefuseReason::Banned { until }).await;
                conn.close(1u32.into(), b"refused");
                return;
            }
            Ok(Err(StoreError::PasswordNeeded)) => {
                drop(entering);
                tracing::info!(%remote, key = %auth::short_id(&key), "no or wrong password, refused");
                // Guessing is slow; the connection counts as active meanwhile.
                tokio::time::sleep(WRONG_PASSWORD_DELAY).await;
                refuse(send, RefuseReason::PasswordNeeded).await;
                conn.close(1u32.into(), b"refused");
                return;
            }
            Ok(Err(e)) => {
                drop(entering);
                tracing::error!(%remote, error = %e, "login failed");
                refuse(send, RefuseReason::ServerError).await;
                conn.close(1u32.into(), b"refused");
                return;
            }
            Err(e) => {
                tracing::error!(%remote, error = %e, "login task failed");
                return;
            }
        };
        let session = self.next_session.fetch_add(1, Ordering::Relaxed);
        let registered = self.register(&conn, login, session, &nickname, (key, card));
        drop(entering);
        let (id, rx) = match registered {
            Ok(v) => v,
            Err(reason) => {
                tracing::info!(%remote, %nickname, ?reason, "refused");
                refuse(send, reason).await;
                conn.close(1u32.into(), b"refused");
                return;
            }
        };
        tracing::info!(user = id, key = %auth::short_id(&key), %remote, %nickname, "joined");
        let writer = tokio::spawn(write_loop(send, rx));

        let reason = tokio::select! {
            r = self.control_loop(id, session, &mut recv) => r,
            e = self.voice_loop(id, &conn) => e.to_string(),
            r = self.upkeep_loop(id, session, &conn) => r,
        };

        self.unregister(id, session);
        conn.close(0u32.into(), b"bye");
        writer.abort();
        tracing::info!(user = id, %remote, %reason, "left");
    }

    /// Waits for the control stream, a valid `Hello` and a valid signature over
    /// the challenge. On refusal returns the send half, if any, to deliver the reason.
    async fn handshake(
        &self,
        conn: &Connection,
    ) -> Result<(SendStream, RecvStream, Introduced), (Option<SendStream>, RefuseReason)> {
        let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
        let (mut send, mut recv) = match tokio::time::timeout_at(deadline, conn.accept_bi()).await {
            Ok(Ok(s)) => s,
            Ok(Err(_)) => return Err((None, RefuseReason::Protocol)),
            Err(_) => return Err((None, RefuseReason::Timeout)),
        };
        let mut body = Vec::new();
        match tokio::time::timeout_at(deadline, read_frame(&mut recv, &mut body)).await {
            Ok(Ok(true)) => {}
            Ok(_) => return Err((Some(send), RefuseReason::Protocol)),
            Err(_) => return Err((Some(send), RefuseReason::Timeout)),
        }
        // Version first: a client of another version may not even parse as Hello.
        match hello_version(&body) {
            Some(CONTROL_VERSION) => {}
            Some(_) => return Err((Some(send), RefuseReason::VersionMismatch)),
            None => return Err((Some(send), RefuseReason::Protocol)),
        }
        let (nickname, key, card) = match ClientMsg::decode(&body) {
            Ok(ClientMsg::Hello {
                nickname,
                public_key,
                card,
                ..
            }) => match validate_nickname(&nickname) {
                Some(n) => (n, public_key, card),
                None => return Err((Some(send), RefuseReason::NicknameInvalid)),
            },
            _ => return Err((Some(send), RefuseReason::Protocol)),
        };

        let Ok(nonce) = auth::nonce() else {
            return Err((Some(send), RefuseReason::ServerError));
        };
        if write_frames(&mut send, &frame(&ServerMsg::Challenge { nonce }))
            .await
            .is_err()
        {
            return Err((None, RefuseReason::Protocol));
        }
        match tokio::time::timeout_at(deadline, read_frame(&mut recv, &mut body)).await {
            Ok(Ok(true)) => {}
            Ok(_) => return Err((Some(send), RefuseReason::Protocol)),
            Err(_) => return Err((Some(send), RefuseReason::Timeout)),
        }
        let Ok(ClientMsg::Authenticate {
            signature,
            password,
        }) = ClientMsg::decode(&body)
        else {
            return Err((Some(send), RefuseReason::Protocol));
        };
        let Ok(exporter) = auth::exporter(conn) else {
            return Err((Some(send), RefuseReason::ServerError));
        };
        if !auth::verify_challenge(&key, &exporter, &nonce, &signature) {
            return Err((Some(send), RefuseReason::AuthFailed));
        }
        let who = Introduced {
            nickname,
            key,
            card,
            password,
        };
        Ok((send, recv, who))
    }

    /// Adds the user, queues its `Welcome` and announces it to everyone else, all
    /// under one lock so every client sees events in the same order. An older
    /// session of the same user is closed and announced as left first.
    fn register(
        &self,
        conn: &Connection,
        Login {
            id,
            role,
            server_muted,
        }: Login,
        session: u64,
        nickname: &str,
        (identity, card): (PublicKey, SealCard),
    ) -> Result<(u32, tokio::sync::mpsc::Receiver<Bytes>), RefuseReason> {
        let mut members = self.members.write().expect("members lock");
        if members.shut {
            return Err(RefuseReason::ServerError);
        }
        if members.has_name(nickname, id) {
            return Err(RefuseReason::NicknameTaken);
        }
        if !members.by_id.contains_key(&id) && members.by_id.len() >= self.cfg.max_peers {
            return Err(RefuseReason::ServerFull);
        }
        if let Some(old) = members.by_id.remove(&id) {
            tracing::info!(user = id, "new session replaces the old one");
            old.conn.close(
                teamsay_transport::CLOSE_REPLACED.into(),
                b"replaced by a new session",
            );
            let cause = LeaveCause::Left;
            members.announce(StateEvent::UserLeft { user: id, cause });
        }
        let user = User {
            id,
            nickname: nickname.to_owned(),
            channel: members.entrance(role),
            muted: false,
            deafened: false,
            server_muted,
            role,
            identity,
            card,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(CONTROL_QUEUE);
        // Announced before the user is in the map: its own join is in the snapshot.
        members.announce(StateEvent::UserJoined(user.clone()));
        members.by_id.insert(
            id,
            Member {
                user,
                session,
                conn: conn.clone(),
                active: Instant::now(),
                tx: tx.clone(),
            },
        );
        let welcome = frame(&ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id: id,
            server_name: self.cfg.server_name.clone(),
            snapshot: members.snapshot(),
        });
        tx.try_send(welcome).expect("fresh queue has room");
        Ok((id, rx))
    }

    /// Removes the user if `session` is still its current one.
    fn unregister(&self, id: u32, session: u64) {
        let mut members = self.members.write().expect("members lock");
        if members.is_current(id, session) {
            members.by_id.remove(&id);
            let cause = LeaveCause::Left;
            members.announce(StateEvent::UserLeft { user: id, cause });
        }
    }

    /// Answers questions beside the control stream, one at a time: the owner's about the
    /// server itself, anybody's about the characters and for another nickname. Returns why it ended.
    async fn upkeep_loop(&self, id: u32, session: u64, conn: &Connection) -> String {
        let mut limiter = RateLimiter::new(MAX_UPKEEP_PER_SEC);
        let mut names = RateLimiter::new(MAX_NAMES_PER_SEC);
        let mut faces = RateLimiter::new(MAX_FACES_PER_SEC);
        loop {
            let (mut send, mut recv) = match conn.accept_bi().await {
                Ok(s) => s,
                Err(e) => return e.to_string(),
            };
            let owner = || {
                let members = self.members.read().expect("members lock");
                let me = members.by_id.get(&id).filter(|m| m.session == session);
                me.is_some_and(|m| m.user.role == RoleId::OWNER)
            };
            if !limiter.allow(Instant::now()) {
                continue;
            }
            let answer = async {
                let mut buf = Vec::new();
                if !read_frame(&mut recv, &mut buf).await.ok()? {
                    return None;
                }
                let ask = Ask::decode(&buf).ok()?;
                buf.clear();
                match ask {
                    Ask::Rename(to) => {
                        let answer = if names.allow(Instant::now()) {
                            self.rename(id, session, &to).await
                        } else {
                            Renamed::Refused
                        };
                        answer.encode_frame(&mut buf);
                    }
                    Ask::Faces(mine) => {
                        if let Some(face) = mine {
                            self.wear(id, session, face, &mut faces);
                        }
                        self.faces().encode_frame(&mut buf);
                    }
                    _ if !owner() => return None,
                    Ask::About => self.cfg.upkeep.about().encode_frame(&mut buf),
                    Ask::Update => {
                        tracing::info!(user = id, "the owner asks for an update");
                        self.cfg.upkeep.update().encode_frame(&mut buf);
                    }
                }
                write_frames(&mut send, &buf).await.ok()?;
                send.finish().ok()
            };
            let _ = tokio::time::timeout(HELLO_TIMEOUT, answer).await;
        }
    }

    fn faces(&self) -> Faces {
        let members = self.members.read().expect("members lock");
        let online = members.by_id.keys();
        Faces(
            online
                .filter_map(|id| Some((*id, *members.faces.get(id)?)))
                .collect(),
        )
    }

    /// Another character (ADR-0026).
    fn wear(&self, id: u32, session: u64, face: u32, limiter: &mut RateLimiter) {
        let mut members = self.members.write().expect("members lock");
        let Some(m) = members.by_id.get(&id).filter(|m| m.session == session) else {
            return;
        };
        let (muted, deafened) = (m.user.muted, m.user.deafened);
        if members.faces.get(&id) == Some(&face) || !limiter.allow(Instant::now()) {
            return;
        }
        members.faces.insert(id, face);
        // Nothing in it is new, which no other event does: whoever knows of characters asks
        // for them, for the others nothing changes.
        members.announce(StateEvent::UserState {
            user: id,
            muted,
            deafened,
        });
    }

    /// Another nickname without connecting again (ADR-0025).
    async fn rename(&self, id: u32, session: u64, to: &str) -> Renamed {
        let Some(to) = validate_nickname(to) else {
            return Renamed::Refused;
        };
        // Nobody enters with the same one meanwhile.
        let _one_at_a_time = self.admin.lock().await;
        if self.members.read().expect("members lock").has_name(&to, id) {
            return Renamed::Taken;
        }
        let (store, name) = (Arc::clone(&self.store), to.clone());
        let saved = tokio::task::spawn_blocking(move || {
            store.lock().expect("store lock").rename(id, &name)
        })
        .await;
        if !matches!(saved, Ok(Ok(()))) {
            tracing::error!(user = id, ?saved, "nickname not saved");
            return Renamed::Refused;
        }
        let mut members = self.members.write().expect("members lock");
        let Some(m) = members.by_id.get_mut(&id).filter(|m| m.session == session) else {
            return Renamed::Refused;
        };
        tracing::info!(user = id, from = %m.user.nickname, %to, "renamed");
        m.user.nickname = to;
        // Clients of any version replace the user they know by this number.
        let user = m.user.clone();
        members.announce(StateEvent::UserJoined(user));
        Renamed::Done
    }

    /// Handles control messages until the stream ends; returns why.
    async fn control_loop(
        self: &Arc<Self>,
        id: u32,
        session: u64,
        recv: &mut RecvStream,
    ) -> String {
        let mut limiter = RateLimiter::new(self.cfg.max_control_per_sec);
        let mut pings = RateLimiter::new(MAX_PINGS_PER_SEC);
        let mut passwords = RateLimiter::new(MAX_PASSWORDS_PER_SEC);
        let mut voice_keys = RateLimiter::new(MAX_VOICE_KEYS_PER_SEC);
        let mut body = Vec::new();
        loop {
            match read_frame(recv, &mut body).await {
                Ok(true) => {}
                Ok(false) => return "control stream closed".into(),
                Err(e) => return e.to_string(),
            }
            match ClientMsg::decode(&body) {
                Ok(ClientMsg::Hello { .. } | ClientMsg::Authenticate { .. }) => {
                    return "handshake message after Welcome".into();
                }
                Ok(ClientMsg::Ping { token }) => {
                    if pings.allow(Instant::now()) {
                        self.send_to(id, session, &ServerMsg::Pong { token });
                    }
                }
                Ok(ClientMsg::Active) => {
                    let mut members = self.members.write().expect("members lock");
                    if let Some(m) = members.by_id.get_mut(&id).filter(|m| m.session == session) {
                        m.active = Instant::now();
                    }
                }
                Ok(ClientMsg::VoiceKey {
                    counter,
                    id: key_id,
                    keys,
                }) => {
                    if voice_keys.allow(Instant::now()) {
                        self.hand_on(id, session, counter, key_id, keys);
                    } else {
                        tracing::debug!(user = id, "too many voice keys, ignored");
                    }
                }
                Ok(ClientMsg::Request {
                    id: request_id,
                    request,
                }) => {
                    let result = if !limiter.allow(Instant::now()) {
                        tracing::debug!(user = id, "control rate limited, refusing request");
                        Err(ErrorCode::RateLimited)
                    } else if is_administrative(&request) {
                        // Its own task: if the user disconnects now, a change already
                        // in the database must still reach `members`.
                        let relay = Arc::clone(self);
                        tokio::spawn(async move { relay.administer(id, session, request).await })
                            .await
                            .unwrap_or(Err(ErrorCode::ServerError))
                    } else if let Request::Enter { channel, password } = request {
                        if passwords.allow(Instant::now()) {
                            self.enter(id, session, channel, password).await
                        } else {
                            Err(ErrorCode::RateLimited)
                        }
                    } else {
                        self.apply(id, session, request)
                    };
                    let reply = ServerMsg::Reply {
                        id: request_id,
                        result,
                    };
                    self.send_to(id, session, &reply);
                }
                Err(e) => return format!("malformed control message: {e}"),
            }
        }
    }

    /// Gives everybody in the user's channel their key to the user's voice.
    fn hand_on(
        &self,
        from: u32,
        session: u64,
        counter: u64,
        id: u32,
        keys: Vec<(u32, WrappedKey)>,
    ) {
        let members = self.members.read().expect("members lock");
        let sender = members.by_id.get(&from).filter(|m| m.session == session);
        let Some(channel) = sender.map(|m| m.user.channel) else {
            return;
        };
        // Each once, however often they are in the list.
        let keys: HashMap<_, _> = keys.into_iter().collect();
        for (to, key) in keys {
            let m = members.by_id.get(&to);
            if let Some(m) = m.filter(|m| m.user.channel == channel && to != from) {
                m.send(&frame(&ServerMsg::VoiceKey {
                    from,
                    counter,
                    id,
                    key,
                }));
            }
        }
    }

    /// Queues a message for one session, unless it is no longer the user's current one.
    fn send_to(&self, id: u32, session: u64, msg: &ServerMsg) {
        let members = self.members.read().expect("members lock");
        if let Some(m) = members.by_id.get(&id).filter(|m| m.session == session) {
            m.send(&frame(msg));
        }
    }

    /// Carries out a request. One that changes nothing is a success without an event.
    fn apply(&self, id: u32, session: u64, request: Request) -> Result<(), ErrorCode> {
        let mut members = self.members.write().expect("members lock");
        let target = match &request {
            Request::Join { channel } => members.channel(*channel).map(|c| {
                let shut = c.locked && !members.admitted.contains(&(c.id, id));
                (c.settings.access.clone(), shut, members.is_full(c))
            }),
            _ => None,
        };
        let role = members.by_id.get(&id).map(|m| m.user.role);
        let mine = role.map_or_else(Default::default, |r| members.roles.permissions(r));
        let Some(me) = members.by_id.get_mut(&id).filter(|m| m.session == session) else {
            // Replaced by a newer session: this one is closed, nobody reads the reply.
            return Ok(());
        };
        if !matches!(request, Request::Snapshot) {
            me.active = Instant::now();
        }
        match request {
            Request::Join { channel } => {
                let (access, shut, full) = target.ok_or(ErrorCode::UnknownChannel)?;
                if channel != me.user.channel {
                    // Who makes the rules is above them.
                    if !mine.has(Permission::ChannelEdit) {
                        if access.is_some_and(|roles| !roles.contains(&me.user.role)) {
                            return Err(ErrorCode::Forbidden);
                        }
                        if shut {
                            return Err(ErrorCode::WrongPassword);
                        }
                        if full {
                            return Err(ErrorCode::ChannelFull);
                        }
                    }
                    me.user.channel = channel;
                    members.announce(StateEvent::UserMoved { user: id, channel });
                }
            }
            Request::SetState { muted, deafened } => {
                if (muted, deafened) != (me.user.muted, me.user.deafened) {
                    me.user.muted = muted;
                    me.user.deafened = deafened;
                    members.announce(StateEvent::UserState {
                        user: id,
                        muted,
                        deafened,
                    });
                }
            }
            Request::Chat {
                target,
                counter,
                body,
                keys,
            } => {
                if !mine.has(Permission::Chat) {
                    return Err(ErrorCode::Forbidden);
                }
                // What it says only the receivers see.
                if body.is_empty() || body.len() > MAX_CHAT_BODY {
                    return Err(ErrorCode::InvalidText);
                }
                let channel = me.user.channel;
                let keys: HashMap<_, _> = keys.into_iter().collect();
                // The sender gets its own message back as confirmation.
                for (to, key) in keys {
                    let Some(m) = members.by_id.get(&to) else {
                        continue;
                    };
                    if target == ChatTarget::Server || m.user.channel == channel {
                        m.send(&frame(&ServerMsg::Chat {
                            from: id,
                            target,
                            counter,
                            body: body.clone(),
                            key,
                        }));
                    }
                }
            }
            Request::Snapshot => {
                let f = frame(&ServerMsg::Snapshot(members.snapshot()));
                if let Some(m) = members.by_id.get(&id) {
                    m.send(&f);
                }
            }
            Request::Enter { .. } => unreachable!("see enter"),
            Request::CreateChannel { .. }
            | Request::EditChannel { .. }
            | Request::MoveChannel { .. }
            | Request::DeleteChannel { .. }
            | Request::ClaimOwner { .. }
            | Request::SetRole { .. }
            | Request::CreateRole(_)
            | Request::EditRole(_)
            | Request::MoveRole { .. }
            | Request::DeleteRole { .. }
            | Request::SetDefaultRole { .. }
            | Request::SetServerMute { .. }
            | Request::Kick { .. }
            | Request::Ban { .. }
            | Request::Unban { .. }
            | Request::SetServerPassword { .. }
            | Request::ListBans { .. }
            | Request::ListAudit { .. } => unreachable!("see administer"),
        }
        Ok(())
    }

    /// Checks the password of a channel and joins it. One password at a time on the whole
    /// server, so that nobody can keep every core and much memory busy with it.
    async fn enter(
        &self,
        id: u32,
        session: u64,
        channel: u32,
        password: Password,
    ) -> Result<(), ErrorCode> {
        let one_at_a_time = self.admin.lock().await;
        let store = Arc::clone(&self.store);
        let right = tokio::task::spawn_blocking(move || {
            let stored = store
                .lock()
                .expect("store lock")
                .channel_password(channel)?;
            Ok::<_, StoreError>(stored.is_none_or(|s| crate::password::verify(&password.0, &s)))
        })
        .await;
        match right {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                tracing::info!(user = id, channel, "wrong channel password");
                return Err(ErrorCode::WrongPassword);
            }
            Ok(Err(e)) => {
                tracing::error!(user = id, error = %e, "channel password not read");
                return Err(ErrorCode::ServerError);
            }
            Err(e) => {
                tracing::error!(user = id, error = %e, "password task failed");
                return Err(ErrorCode::ServerError);
            }
        }
        {
            let mut members = self.members.write().expect("members lock");
            if members.channel(channel).is_some_and(|c| c.locked) {
                members.admitted.insert((channel, id));
            }
        }
        drop(one_at_a_time);
        self.apply(id, session, Request::Join { channel })
    }

    /// Carries out a request that needs a role: database first, then the state everyone
    /// sees.
    async fn administer(&self, id: u32, session: u64, request: Request) -> Result<(), ErrorCode> {
        let _one_at_a_time = self.admin.lock().await;
        let online: Vec<u32>;
        {
            let members = self.members.read().expect("members lock");
            if !members.is_current(id, session) {
                return Ok(());
            }
            if matches!(&request, Request::Kick { user, .. } if !members.by_id.contains_key(user)) {
                return Err(ErrorCode::UnknownUser);
            }
            online = members.by_id.keys().copied().collect();
        }
        let new_password = match &request {
            Request::EditChannel {
                channel,
                password: Some(_),
                ..
            } => Some(*channel),
            _ => None,
        };
        let store = Arc::clone(&self.store);
        let done = tokio::task::spawn_blocking(move || {
            change(&mut store.lock().expect("store lock"), id, &online, request)
        })
        .await;
        let done = match done {
            Ok(Ok(done)) => done,
            Ok(Err(StoreError::Refused(code))) => {
                tracing::info!(user = id, ?code, "administrative request refused");
                return Err(code);
            }
            Ok(Err(e)) => {
                tracing::error!(user = id, error = %e, "administrative request failed");
                return Err(ErrorCode::ServerError);
            }
            Err(e) => {
                tracing::error!(user = id, error = %e, "administrative task failed");
                return Err(ErrorCode::ServerError);
            }
        };

        let mut members = self.members.write().expect("members lock");
        if let Some(channel) = new_password {
            members.admit_only_those_inside(channel);
        }
        match done {
            Done::Changed(events) => {
                for event in events {
                    tracing::info!(user = id, ?event, "administrative change");
                    members.change(event);
                }
                members.enforce_access();
            }
            Done::Removed {
                user,
                cause,
                reason,
            } => {
                tracing::info!(user = id, target = user, ?cause, "user removed");
                if let Some(m) = members.by_id.remove(&user) {
                    let code = match cause {
                        LeaveCause::Banned => CLOSE_BANNED,
                        _ => CLOSE_KICKED,
                    };
                    m.conn.close(code.into(), reason.as_bytes());
                    members.announce(StateEvent::UserLeft { user, cause });
                }
            }
            Done::Answer(msg) => {
                if let Some(m) = members.by_id.get(&id) {
                    m.send(&frame(&msg));
                }
            }
        }
        Ok(())
    }

    async fn voice_loop(
        &self,
        id: u32,
        conn: &Connection,
    ) -> teamsay_transport::quinn::ConnectionError {
        let mut limiter = RateLimiter::new(self.cfg.max_packets_per_sec);
        let mut out = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
        loop {
            let datagram = match conn.read_datagram().await {
                Ok(d) => d,
                Err(e) => return e,
            };
            if !limiter.allow(Instant::now()) {
                tracing::trace!(user = id, "rate limited, dropping datagram");
                continue;
            }
            let voice = match ClientVoice::decode(&datagram) {
                Ok(v) => v,
                Err(e) => {
                    tracing::debug!(user = id, error = %e, "dropping malformed datagram");
                    continue;
                }
            };
            voice.relay(id).encode(&mut out);
            self.fan_out(id, Bytes::copy_from_slice(&out));
        }
    }

    fn fan_out(&self, from: u32, packet: Bytes) {
        let members = self.members.read().expect("members lock");
        let Some(sender) = members.by_id.get(&from) else {
            return;
        };
        let u = &sender.user;
        if u.muted || u.server_muted || !members.roles.can(u.role, Permission::Speak) {
            return;
        }
        let channel = sender.user.channel;
        if members.channel(channel).is_none_or(|c| c.settings.afk) {
            return;
        }
        for (&id, m) in members.by_id.iter() {
            if id == from || m.user.channel != channel || m.user.deafened {
                continue;
            }
            // Unreliable by design: a full send buffer drops the frame, as a lost
            // packet would; the receiver's PLC covers it.
            if let Err(e) = m.conn.send_datagram(packet.clone()) {
                tracing::trace!(user = id, error = %e, "datagram not sent");
            }
        }
    }
}

/// Checks and stores an administrative request of the user `id`. `online` is everyone
/// connected.
fn change(
    store: &mut Store,
    id: u32,
    online: &[u32],
    request: Request,
) -> Result<Done, StoreError> {
    Ok(match request {
        Request::CreateChannel { settings, password } => {
            let c = store.create_channel(id, &settings, &password)?;
            Done::Changed(vec![StateEvent::ChannelCreated(c)])
        }
        Request::EditChannel {
            channel,
            settings,
            password,
        } => {
            let changed = store.edit_channel(id, channel, &settings, password.as_ref())?;
            let event = changed.map(StateEvent::ChannelChanged);
            Done::Changed(event.into_iter().collect())
        }
        Request::MoveChannel { channel, to } => {
            let place = store.move_channel(id, channel, to)?;
            let event = place.map(|to| StateEvent::ChannelMoved { channel, to });
            Done::Changed(event.into_iter().collect())
        }
        Request::DeleteChannel { channel } => {
            store.delete_channel(id, channel)?;
            Done::Changed(vec![StateEvent::ChannelDeleted { channel }])
        }
        Request::ClaimOwner { token } => Done::Changed(store.claim_owner(id, &token.0)?),
        Request::SetRole { user, role } => Done::Changed(store.set_role(id, user, role)?),
        Request::CreateRole(settings) => {
            let all = store.create_role(id, &settings)?;
            Done::Changed(vec![StateEvent::RolesChanged(all)])
        }
        Request::EditRole(role) => {
            let all = store.edit_role(id, &role)?;
            Done::Changed(all.map(StateEvent::RolesChanged).into_iter().collect())
        }
        Request::MoveRole { role, to } => {
            let all = store.move_role(id, role, to)?;
            Done::Changed(all.map(StateEvent::RolesChanged).into_iter().collect())
        }
        Request::DeleteRole { role } => Done::Changed(store.delete_role(id, role, online)?),
        Request::SetDefaultRole { role } => {
            Done::Changed(store.set_default_role(id, role, online)?)
        }
        Request::SetServerMute { user, muted } => {
            let changed = store.set_server_mute(id, user, muted)?;
            let event = StateEvent::UserServerMuted { user, muted };
            Done::Changed(changed.then_some(event).into_iter().collect())
        }
        Request::Kick { user, reason } => Done::Removed {
            user,
            cause: LeaveCause::Kicked,
            reason: store.kick(id, user, &reason)?,
        },
        Request::Ban {
            user,
            minutes,
            reason,
        } => Done::Removed {
            user,
            cause: LeaveCause::Banned,
            reason: store.ban(id, user, minutes, &reason)?,
        },
        Request::Unban { user } => {
            store.unban(id, user)?;
            Done::Changed(Vec::new())
        }
        Request::SetServerPassword { password } => {
            store.set_server_password(id, &password, online)?;
            let locked = !password.0.is_empty();
            Done::Changed(vec![StateEvent::ServerLocked { locked }])
        }
        Request::ListBans { before } => Done::Answer(ServerMsg::Bans {
            before,
            bans: store.bans_for(id, before)?,
        }),
        Request::ListAudit { before } => Done::Answer(ServerMsg::Audit {
            before,
            entries: store.audit_for(id, before)?,
        }),
        Request::Join { .. }
        | Request::Enter { .. }
        | Request::SetState { .. }
        | Request::Chat { .. }
        | Request::Snapshot => unreachable!("not administrative"),
    })
}

fn is_administrative(r: &Request) -> bool {
    match r {
        Request::CreateChannel { .. }
        | Request::EditChannel { .. }
        | Request::MoveChannel { .. }
        | Request::DeleteChannel { .. }
        | Request::ClaimOwner { .. }
        | Request::SetRole { .. }
        | Request::CreateRole(_)
        | Request::EditRole(_)
        | Request::MoveRole { .. }
        | Request::DeleteRole { .. }
        | Request::SetDefaultRole { .. }
        | Request::SetServerMute { .. }
        | Request::Kick { .. }
        | Request::Ban { .. }
        | Request::Unban { .. }
        | Request::SetServerPassword { .. }
        | Request::ListBans { .. }
        | Request::ListAudit { .. } => true,
        Request::Join { .. }
        | Request::Enter { .. }
        | Request::SetState { .. }
        | Request::Chat { .. }
        | Request::Snapshot => false,
    }
}

fn frame(msg: &ServerMsg) -> Bytes {
    let mut out = Vec::new();
    msg.encode_frame(&mut out);
    out.into()
}

async fn write_loop(mut send: SendStream, mut rx: tokio::sync::mpsc::Receiver<Bytes>) {
    while let Some(f) = rx.recv().await {
        if write_frames(&mut send, &f).await.is_err() {
            return;
        }
    }
    let _ = send.finish();
}

/// Sends `Refused` and waits briefly for the client to read it before the caller
/// closes the connection (closing discards unsent stream data).
async fn refuse(mut send: SendStream, reason: RefuseReason) {
    let f = frame(&ServerMsg::Refused { reason });
    if write_frames(&mut send, &f).await.is_ok() && send.finish().is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(1), send.stopped()).await;
    }
}

/// Fixed one-second window per user.
struct RateLimiter {
    limit: u32,
    window_start: Option<Instant>,
    count: u32,
}

impl RateLimiter {
    fn new(limit: u32) -> Self {
        Self {
            limit,
            window_start: None,
            count: 0,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        let fresh = self
            .window_start
            .is_none_or(|start| now.duration_since(start) >= Duration::from_secs(1));
        if fresh {
            self.window_start = Some(now);
            self.count = 0;
        }
        if self.count < self.limit {
            self.count += 1;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_resets_each_second() {
        let t0 = Instant::now();
        let mut rl = RateLimiter::new(3);
        assert!(rl.allow(t0));
        assert!(rl.allow(t0));
        assert!(rl.allow(t0 + Duration::from_millis(500)));
        assert!(!rl.allow(t0 + Duration::from_millis(999)));
        assert!(rl.allow(t0 + Duration::from_secs(1)));
        assert!(rl.allow(t0 + Duration::from_millis(1100)));
    }

    /// Two people in the lobby of a server with a raid channel for one and an AFK
    /// channel, which takes people after half an hour.
    #[tokio::test]
    async fn who_is_away_is_moved_and_a_full_channel_is_passed_over() {
        use teamsay_protocol::channel::ChannelSettings;
        use teamsay_transport::auth::ClientKey;
        use teamsay_transport::control::hello;

        let relay = Relay::new(RelayConfig::default(), Store::open_in_memory().unwrap()).unwrap();
        let id = teamsay_transport::ServerIdentity::generate(vec!["localhost".into()]).unwrap();
        let local = "127.0.0.1:0".parse().unwrap();
        let ep = teamsay_transport::server_endpoint(local, &id).unwrap();
        let addr = ep.local_addr().unwrap();
        tokio::spawn(Arc::clone(&relay).serve(ep));
        let client = teamsay_transport::client_endpoint(local).unwrap();
        let mut sessions = Vec::new();
        for name in ["a", "b"] {
            let conn = teamsay_transport::connect(&client, addr, "localhost", id.fingerprint())
                .await
                .unwrap();
            let key = ClientKey::ephemeral().unwrap();
            sessions.push((hello(&conn, name, &key).await.unwrap(), conn));
        }
        let (a, b) = (sessions[0].0.2.user_id, sessions[1].0.2.user_id);

        let mut members = relay.members.write().unwrap();
        let channel = |id, afk, limit| Channel {
            id,
            settings: ChannelSettings {
                afk,
                limit,
                idle_minutes: if afk { 30 } else { 0 },
                ..ChannelSettings::named(format!("c{id}"))
            },
            locked: false,
        };
        members.channels = vec![channel(9, true, 0), channel(1, false, 0)];
        let places = |m: &Members| (m.by_id[&a].user.channel, m.by_id[&b].user.channel);
        let minutes = |n: u64| Duration::from_secs(n * 60);
        let start = Instant::now();
        members.move_away(start + minutes(29));
        assert_eq!(places(&members), (1, 1));
        members.by_id.get_mut(&b).unwrap().active = start + minutes(10);
        members.move_away(start + minutes(31));
        assert_eq!(places(&members), (9, 1));

        // Newcomers never start in the AFK channel, nor in a full one if they can help it.
        assert_eq!(members.entrance(RoleId::MEMBER), 1);
        members.channels[1].settings.limit = 1;
        assert_eq!(members.entrance(RoleId::MEMBER), 1);
        members.channels.push(channel(2, false, 5));
        assert_eq!(members.entrance(RoleId::MEMBER), 2);
    }

    /// Otherwise a login that has just read "not banned" could enter after the ban.
    #[tokio::test]
    async fn a_login_waits_for_an_administrative_change_under_way() {
        use teamsay_transport::TransportError;
        use teamsay_transport::auth::ClientKey;
        use teamsay_transport::control::hello;

        let mut store = Store::open_in_memory().unwrap();
        let key = ClientKey::ephemeral().unwrap();
        let owner = store.login(&[1; 32], "owner").unwrap().id;
        let user = store.login(&key.public_key(), "a").unwrap().id;
        let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
        store.claim_owner(owner, &token).unwrap();
        let relay = Relay::new(RelayConfig::default(), store).unwrap();
        let id = teamsay_transport::ServerIdentity::generate(vec!["localhost".into()]).unwrap();
        let local = "127.0.0.1:0".parse().unwrap();
        let ep = teamsay_transport::server_endpoint(local, &id).unwrap();
        let addr = ep.local_addr().unwrap();
        tokio::spawn(Arc::clone(&relay).serve(ep));

        let change = relay.admin.lock().await;
        let client = teamsay_transport::client_endpoint(local).unwrap();
        let conn = teamsay_transport::connect(&client, addr, "localhost", id.fingerprint())
            .await
            .unwrap();
        let login = tokio::spawn(async move { hello(&conn, "a", &key).await.map(|v| v.2) });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!login.is_finished());
        let store = Arc::clone(&relay.store);
        store.lock().unwrap().ban(owner, user, 0, "").unwrap();
        drop(change);
        match login.await.unwrap() {
            Err(TransportError::Refused(r)) => assert_eq!(r, RefuseReason::Banned { until: 0 }),
            r => panic!("expected a refusal, got {r:?}"),
        }
    }
}
