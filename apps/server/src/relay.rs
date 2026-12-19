//! Voice relay with channels (PRD §7.1, ADR-0005).
//!
//! A connection becomes a user after the control handshake: the client opens a
//! bidirectional stream and sends `Hello` with a nickname; the server answers
//! `Welcome` with every channel and user, and from then on sends events as users
//! join, leave, move, mute or chat.
//!
//! Each valid voice datagram is re-encoded once with the sender's user id and sent,
//! without decoding the audio, to the other users of the sender's channel who are
//! not deafened. Voice from muted users and from connections without `Welcome` is
//! dropped.
//!
//! Not yet: authentication, permissions, persistent channels (PRD §9, P1/P2).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::control::{
    CONTROL_VERSION, Channel, ChatTarget, ClientMsg, RefuseReason, ServerMsg, User, validate_chat,
    validate_nickname,
};
use teamsay_protocol::voice::ClientVoice;
use teamsay_transport::control::{read_frame, write_frames};
use teamsay_transport::quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream};

/// Time a new connection has to open the control stream and send `Hello`.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Control frames queued for one user before the server gives up on it.
const CONTROL_QUEUE: usize = 256;

#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Connections beyond this are refused (PRD §13: 100 for the MVP).
    pub max_peers: usize,
    /// Voice datagrams accepted per user per second; the rest are dropped.
    /// Nominal rate is 50 (20 ms frames).
    pub max_packets_per_sec: u32,
    /// Control messages accepted per user per second; the rest are dropped.
    pub max_control_per_sec: u32,
    pub server_name: String,
    /// Channel names in display order; ids are 1, 2, ... New users join the first.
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

pub struct Relay {
    cfg: RelayConfig,
    channels: Vec<Channel>,
    members: RwLock<HashMap<u32, Member>>,
    /// Connections accepted or in handshake; bounds work before a user is registered.
    active: AtomicUsize,
    next_id: AtomicU32,
}

impl Relay {
    /// Panics if `cfg.channels` is empty.
    pub fn new(cfg: RelayConfig) -> Arc<Self> {
        assert!(!cfg.channels.is_empty(), "at least one channel");
        let channels = cfg
            .channels
            .iter()
            .zip(1..)
            .map(|(name, id)| Channel {
                id,
                name: name.clone(),
            })
            .collect();
        Arc::new(Self {
            cfg,
            channels,
            members: RwLock::new(HashMap::new()),
            active: AtomicUsize::new(0),
            next_id: AtomicU32::new(1),
        })
    }

    /// Registered users, i.e. connections past `Welcome`.
    pub fn peer_count(&self) -> usize {
        self.members.read().expect("members lock").len()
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

    async fn handle(&self, incoming: Incoming) {
        let remote = incoming.remote_address();
        let conn = match teamsay_transport::accept(incoming).await {
            Ok(c) => c,
            Err(e) => {
                tracing::info!(%remote, error = %e, "handshake failed");
                return;
            }
        };
        let (send, mut recv, nickname) = match self.await_hello(&conn).await {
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
        let (id, rx) = match self.register(&conn, &nickname) {
            Ok(v) => v,
            Err(reason) => {
                tracing::info!(%remote, %nickname, ?reason, "refused");
                refuse(send, reason).await;
                conn.close(1u32.into(), b"refused");
                return;
            }
        };
        tracing::info!(user = id, %remote, %nickname, "joined");
        let writer = tokio::spawn(write_loop(send, rx));

        let reason = tokio::select! {
            r = self.control_loop(id, &mut recv) => r,
            e = self.voice_loop(id, &conn) => e.to_string(),
        };

        self.unregister(id);
        conn.close(0u32.into(), b"bye");
        writer.abort();
        tracing::info!(user = id, %remote, %reason, "left");
    }

    /// Waits for the control stream and a valid `Hello`. On refusal returns the send
    /// half, if any, to deliver the reason.
    async fn await_hello(
        &self,
        conn: &Connection,
    ) -> Result<(SendStream, RecvStream, String), (Option<SendStream>, RefuseReason)> {
        let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
        let (send, mut recv) = match tokio::time::timeout_at(deadline, conn.accept_bi()).await {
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
        match ClientMsg::decode(&body) {
            Ok(ClientMsg::Hello {
                version: CONTROL_VERSION,
                nickname,
            }) => match validate_nickname(&nickname) {
                Some(n) => Ok((send, recv, n)),
                None => Err((Some(send), RefuseReason::NicknameInvalid)),
            },
            Ok(ClientMsg::Hello { .. }) => Err((Some(send), RefuseReason::VersionMismatch)),
            _ => Err((Some(send), RefuseReason::Protocol)),
        }
    }

    /// Adds the user, queues its `Welcome` and announces it to everyone else, all
    /// under one lock so every client sees events in the same order.
    fn register(
        &self,
        conn: &Connection,
        nickname: &str,
    ) -> Result<(u32, tokio::sync::mpsc::Receiver<Bytes>), RefuseReason> {
        let mut members = self.members.write().expect("members lock");
        let lower = nickname.to_lowercase();
        if members
            .values()
            .any(|m| m.user.nickname.to_lowercase() == lower)
        {
            return Err(RefuseReason::NicknameTaken);
        }
        if members.len() >= self.cfg.max_peers {
            return Err(RefuseReason::ServerFull);
        }
        let id = loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 && !members.contains_key(&id) {
                break id;
            }
        };
        let user = User {
            id,
            nickname: nickname.to_owned(),
            channel: self.channels[0].id,
            muted: false,
            deafened: false,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(CONTROL_QUEUE);
        let mut users: Vec<User> = members.values().map(|m| m.user.clone()).collect();
        users.push(user.clone());
        users.sort_by_key(|u| u.id);
        let welcome = frame(&ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id: id,
            server_name: self.cfg.server_name.clone(),
            channels: self.channels.clone(),
            users,
        });
        tx.try_send(welcome).expect("fresh queue has room");
        let joined = frame(&ServerMsg::UserJoined(user.clone()));
        for m in members.values() {
            m.send(&joined);
        }
        members.insert(
            id,
            Member {
                user,
                conn: conn.clone(),
                tx,
            },
        );
        Ok((id, rx))
    }

    fn unregister(&self, id: u32) {
        let mut members = self.members.write().expect("members lock");
        if members.remove(&id).is_some() {
            let left = frame(&ServerMsg::UserLeft { user: id });
            for m in members.values() {
                m.send(&left);
            }
        }
    }

    /// Handles control messages until the stream ends; returns why.
    async fn control_loop(&self, id: u32, recv: &mut RecvStream) -> String {
        let mut limiter = RateLimiter::new(self.cfg.max_control_per_sec);
        let mut body = Vec::new();
        loop {
            match read_frame(recv, &mut body).await {
                Ok(true) => {}
                Ok(false) => return "control stream closed".into(),
                Err(e) => return e.to_string(),
            }
            if !limiter.allow(Instant::now()) {
                tracing::debug!(user = id, "control rate limited, dropping message");
                continue;
            }
            match ClientMsg::decode(&body) {
                Ok(ClientMsg::Hello { .. }) => return "second Hello".into(),
                Ok(msg) => self.apply(id, msg),
                Err(e) => return format!("malformed control message: {e}"),
            }
        }
    }

    fn apply(&self, id: u32, msg: ClientMsg) {
        let mut members = self.members.write().expect("members lock");
        let Some(me) = members.get_mut(&id) else {
            return;
        };
        let event = match msg {
            ClientMsg::Hello { .. } => return,
            ClientMsg::Join { channel } => {
                if channel == me.user.channel || !self.channels.iter().any(|c| c.id == channel) {
                    return;
                }
                me.user.channel = channel;
                ServerMsg::UserMoved { user: id, channel }
            }
            ClientMsg::SetState { muted, deafened } => {
                if (muted, deafened) == (me.user.muted, me.user.deafened) {
                    return;
                }
                me.user.muted = muted;
                me.user.deafened = deafened;
                ServerMsg::UserState {
                    user: id,
                    muted,
                    deafened,
                }
            }
            ClientMsg::Chat { target, text } => {
                let Some(text) = validate_chat(&text) else {
                    return;
                };
                let channel = me.user.channel;
                let f = frame(&ServerMsg::Chat {
                    from: id,
                    target,
                    text,
                });
                // The sender gets its own message back as confirmation.
                for m in members.values() {
                    if target == ChatTarget::Server || m.user.channel == channel {
                        m.send(&f);
                    }
                }
                return;
            }
        };
        let f = frame(&event);
        for m in members.values() {
            m.send(&f);
        }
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
        let Some(sender) = members.get(&from) else {
            return;
        };
        if sender.user.muted {
            return;
        }
        let channel = sender.user.channel;
        for (&id, m) in members.iter() {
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
