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
//! Channels live in the database; administrators change them with requests
//! (ADR-0013). Not yet: roles, bans, server password (PRD §10–12).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::control::{
    CONTROL_VERSION, Channel, ChatTarget, ClientMsg, ErrorCode, PublicKey, RefuseReason, Request,
    ServerMsg, Snapshot, StateEvent, User, hello_version, validate_chat, validate_nickname,
};
use teamsay_protocol::voice::ClientVoice;
use teamsay_transport::auth;
use teamsay_transport::control::{read_frame, write_frames};
use teamsay_transport::quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream};

use crate::store::{Login, Store, StoreError};

/// Time a new connection has to open the control stream and authenticate.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Control frames queued for one user before the server gives up on it.
const CONTROL_QUEUE: usize = 256;
/// Pings answered per user per second, apart from the request limit so that a burst
/// of requests cannot make the server look dead. The rest are ignored.
const MAX_PINGS_PER_SEC: u32 = 5;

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
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            max_peers: 100,
            max_packets_per_sec: 100,
            max_control_per_sec: 20,
            server_name: "Team Say".into(),
            channels: vec!["Лобби".into()],
        }
    }
}

struct Member {
    user: User,
    /// Tells this session apart from a later one of the same user.
    session: u64,
    conn: Connection,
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
    /// In display order, never empty.
    channels: Vec<Channel>,
    by_id: HashMap<u32, Member>,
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
            channels: self.channels.clone(),
            users,
        }
    }
}

pub struct Relay {
    cfg: RelayConfig,
    members: RwLock<Members>,
    /// Connections accepted or in handshake; bounds work before a user is registered.
    active: AtomicUsize,
    next_session: AtomicU64,
    store: Arc<Mutex<Store>>,
    /// One administrative change at a time, so that the database and `members` change
    /// in the same order.
    admin: tokio::sync::Mutex<()>,
}

impl Relay {
    /// Panics if `cfg.channels` is empty.
    pub fn new(cfg: RelayConfig, mut store: Store) -> Result<Arc<Self>, StoreError> {
        assert!(!cfg.channels.is_empty(), "at least one channel");
        let members = Members {
            channels: store.channels_or_init(&cfg.channels)?,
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
        members.channels.iter().map(|c| c.name.clone()).collect()
    }

    /// Accepts connections until the endpoint is closed.
    pub async fn serve(self: Arc<Self>, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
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

    async fn handle(self: &Arc<Self>, incoming: Incoming) {
        let remote = incoming.remote_address();
        let conn = match teamsay_transport::accept(incoming).await {
            Ok(c) => c,
            Err(e) => {
                tracing::info!(%remote, error = %e, "handshake failed");
                return;
            }
        };
        let (send, mut recv, nickname, key) = match self.handshake(&conn).await {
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
        let store = Arc::clone(&self.store);
        let login = tokio::task::spawn_blocking(move || {
            store
                .lock()
                .expect("store lock")
                .login(&key, &nickname)
                .map(|login| (login, nickname))
        })
        .await;
        let (login, nickname) = match login {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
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
        let (id, rx) = match self.register(&conn, login, session, &nickname) {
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
        };

        self.unregister(id, session);
        conn.close(0u32.into(), b"bye");
        writer.abort();
        tracing::info!(user = id, %remote, %reason, "left");
    }

    /// Waits for the control stream, a valid `Hello` and a valid signature over
    /// the challenge. On refusal returns the send half, if any, to deliver the reason.
    #[allow(clippy::type_complexity)]
    async fn handshake(
        &self,
        conn: &Connection,
    ) -> Result<(SendStream, RecvStream, String, PublicKey), (Option<SendStream>, RefuseReason)>
    {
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
        let (nickname, key) = match ClientMsg::decode(&body) {
            Ok(ClientMsg::Hello {
                nickname,
                public_key,
                ..
            }) => match validate_nickname(&nickname) {
                Some(n) => (n, public_key),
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
        let Ok(ClientMsg::Authenticate { signature }) = ClientMsg::decode(&body) else {
            return Err((Some(send), RefuseReason::Protocol));
        };
        let Ok(exporter) = auth::exporter(conn) else {
            return Err((Some(send), RefuseReason::ServerError));
        };
        if !auth::verify_challenge(&key, &exporter, &nonce, &signature) {
            return Err((Some(send), RefuseReason::AuthFailed));
        }
        Ok((send, recv, nickname, key))
    }

    /// Adds the user, queues its `Welcome` and announces it to everyone else, all
    /// under one lock so every client sees events in the same order. An older
    /// session of the same user is closed and announced as left first.
    fn register(
        &self,
        conn: &Connection,
        Login { id, admin }: Login,
        session: u64,
        nickname: &str,
    ) -> Result<(u32, tokio::sync::mpsc::Receiver<Bytes>), RefuseReason> {
        let mut members = self.members.write().expect("members lock");
        let lower = nickname.to_lowercase();
        if members
            .by_id
            .iter()
            .any(|(&other, m)| other != id && m.user.nickname.to_lowercase() == lower)
        {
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
            members.announce(StateEvent::UserLeft { user: id });
        }
        let user = User {
            id,
            nickname: nickname.to_owned(),
            channel: members.channels[0].id,
            muted: false,
            deafened: false,
            admin,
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
        if members.by_id.get(&id).is_some_and(|m| m.session == session) {
            members.by_id.remove(&id);
            members.announce(StateEvent::UserLeft { user: id });
        }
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
        let known = matches!(&request, Request::Join { channel }
            if members.channels.iter().any(|c| c.id == *channel));
        let Some(me) = members.by_id.get_mut(&id).filter(|m| m.session == session) else {
            // Replaced by a newer session: this one is closed, nobody reads the reply.
            return Ok(());
        };
        match request {
            Request::Join { channel } => {
                if !known {
                    return Err(ErrorCode::UnknownChannel);
                }
                if channel != me.user.channel {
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
            Request::Chat { target, text } => {
                let text = validate_chat(&text).ok_or(ErrorCode::InvalidText)?;
                let channel = me.user.channel;
                let f = frame(&ServerMsg::Chat {
                    from: id,
                    target,
                    text,
                });
                // The sender gets its own message back as confirmation.
                for m in members.by_id.values() {
                    if target == ChatTarget::Server || m.user.channel == channel {
                        m.send(&f);
                    }
                }
            }
            Request::Snapshot => {
                let f = frame(&ServerMsg::Snapshot(members.snapshot()));
                if let Some(m) = members.by_id.get(&id) {
                    m.send(&f);
                }
            }
            Request::CreateChannel { .. }
            | Request::RenameChannel { .. }
            | Request::DeleteChannel { .. }
            | Request::ClaimAdmin { .. } => unreachable!("see administer"),
        }
        Ok(())
    }

    /// Carries out a channel or administrator request: database first, then the
    /// state everyone sees.
    async fn administer(&self, id: u32, session: u64, request: Request) -> Result<(), ErrorCode> {
        let _one_at_a_time = self.admin.lock().await;
        let current = {
            let members = self.members.read().expect("members lock");
            members.by_id.get(&id).is_some_and(|m| m.session == session)
        };
        if !current {
            return Ok(());
        }
        let store = Arc::clone(&self.store);
        let done = tokio::task::spawn_blocking(move || {
            let mut store = store.lock().expect("store lock");
            Ok(match request {
                Request::CreateChannel { name } => {
                    StateEvent::ChannelCreated(store.create_channel(id, &name)?)
                }
                Request::RenameChannel { channel, name } => {
                    let c = store.rename_channel(id, channel, &name)?;
                    StateEvent::ChannelRenamed {
                        channel: c.id,
                        name: c.name,
                    }
                }
                Request::DeleteChannel { channel } => {
                    store.delete_channel(id, channel)?;
                    StateEvent::ChannelDeleted { channel }
                }
                Request::ClaimAdmin { token } => {
                    store.claim_admin(id, &token.0)?;
                    StateEvent::UserAdmin {
                        user: id,
                        admin: true,
                    }
                }
                _ => unreachable!("not administrative"),
            })
        })
        .await;
        let event = match done {
            Ok(Ok(event)) => event,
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
        tracing::info!(user = id, ?event, "administrative change");

        let mut members = self.members.write().expect("members lock");
        match &event {
            StateEvent::ChannelCreated(c) => members.channels.push(c.clone()),
            StateEvent::ChannelRenamed { channel, name } => {
                if let Some(c) = members.channels.iter_mut().find(|c| c.id == *channel) {
                    c.name.clone_from(name);
                }
            }
            StateEvent::ChannelDeleted { channel } => {
                members.channels.retain(|c| c.id != *channel);
                let refuge = members.channels[0].id;
                let mut moved = Vec::new();
                for (&user, m) in &mut members.by_id {
                    if m.user.channel == *channel {
                        m.user.channel = refuge;
                        moved.push(user);
                    }
                }
                for user in moved {
                    members.announce(StateEvent::UserMoved {
                        user,
                        channel: refuge,
                    });
                }
            }
            StateEvent::UserAdmin { user, admin } => {
                if let Some(m) = members.by_id.get_mut(user) {
                    m.user.admin = *admin;
                }
            }
            _ => {}
        }
        members.announce(event);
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
        if sender.user.muted {
            return;
        }
        let channel = sender.user.channel;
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

fn is_administrative(r: &Request) -> bool {
    match r {
        Request::CreateChannel { .. }
        | Request::RenameChannel { .. }
        | Request::DeleteChannel { .. }
        | Request::ClaimAdmin { .. } => true,
        Request::Join { .. }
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
}
