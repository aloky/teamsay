//! Relay behaviour over real QUIC connections on localhost.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use teamsay_protocol::channel::{ChannelSettings, Password};
use teamsay_protocol::control::upkeep::Renamed;
use teamsay_protocol::control::{
    ChatTarget, ClientMsg, ErrorCode, LeaveCause, OwnerToken, RefuseReason, Request, ServerMsg,
    StateEvent,
};
use teamsay_protocol::moderation::{AuditAction, RoleId, RoleSettings};
use teamsay_protocol::voice::{ClientVoice, ServerVoice};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_transport::TransportError;
use teamsay_transport::auth::ClientKey;
use teamsay_transport::control::{
    Welcome, faces, hello, hello_with, read_frame, rename, write_frames,
};
use teamsay_transport::quinn::{Connection, ConnectionError, RecvStream, SendStream};
use teamsay_transport::{CLOSE_BANNED, CLOSE_KICKED, Fingerprint, ServerIdentity};

struct Server {
    addr: SocketAddr,
    pin: Fingerprint,
    relay: Arc<Relay>,
}

fn config() -> RelayConfig {
    RelayConfig {
        server_name: "Тест".into(),
        channels: vec!["Лобби".into(), "Рейд".into()],
        ..RelayConfig::default()
    }
}

const LOBBY: u32 = 1;
const RAID: u32 = 2;

fn start(cfg: RelayConfig) -> Server {
    start_with(cfg, Store::open_in_memory().unwrap())
}

fn start_with(cfg: RelayConfig, store: Store) -> Server {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = teamsay_transport::server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let relay = Relay::new(cfg, store).unwrap();
    let server = Server {
        addr: ep.local_addr().unwrap(),
        pin: id.fingerprint(),
        relay: Arc::clone(&relay),
    };
    tokio::spawn(relay.serve(ep));
    server
}

async fn connect(s: &Server) -> Connection {
    let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    teamsay_transport::connect(&ep, s.addr, "localhost", s.pin)
        .await
        .unwrap()
}

struct Client {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    welcome: Welcome,
}

impl Client {
    fn id(&self) -> u32 {
        self.welcome.user_id
    }

    async fn write(&mut self, msg: ClientMsg) {
        let mut f = Vec::new();
        msg.encode_frame(&mut f);
        write_frames(&mut self.send, &f).await.unwrap();
    }

    /// Sends a request without waiting; its reply is skipped by [`Client::event`].
    async fn say(&mut self, request: Request) {
        self.write(ClientMsg::Request { id: 0, request }).await;
    }

    /// Sends a request and returns what arrives up to its reply, and the reply.
    async fn ask(&mut self, id: u32, request: Request) -> (Vec<ServerMsg>, Result<(), ErrorCode>) {
        self.write(ClientMsg::Request { id, request }).await;
        let mut before = Vec::new();
        loop {
            // Not a silence to notice: a password takes a slow computer a while.
            match self.within(10_000).await.expect("no reply") {
                ServerMsg::Reply { id: got, result } if got == id => return (before, result),
                m => before.push(m),
            }
        }
    }

    /// Next state event, revision dropped, or `None` after silence.
    async fn state(&mut self) -> Option<StateEvent> {
        loop {
            if let ServerMsg::Event { event, .. } = self.event().await? {
                return Some(event);
            }
        }
    }

    /// Next message that is not a reply, or `None` after 300 ms of silence.
    async fn event(&mut self) -> Option<ServerMsg> {
        loop {
            match self.message().await? {
                ServerMsg::Reply { .. } => {}
                m => return Some(m),
            }
        }
    }

    /// Next control message, or `None` after 300 ms of silence.
    async fn message(&mut self) -> Option<ServerMsg> {
        self.within(300).await
    }

    async fn within(&mut self, ms: u64) -> Option<ServerMsg> {
        let mut body = Vec::new();
        let got = tokio::time::timeout(
            Duration::from_millis(ms),
            read_frame(&mut self.recv, &mut body),
        )
        .await
        .ok()?
        .ok()?;
        got.then(|| ServerMsg::decode(&body).unwrap())
    }

    /// Skips state events until one matches.
    async fn expect(&mut self, want: impl Fn(&StateEvent) -> bool) -> StateEvent {
        loop {
            let e = self.state().await.expect("expected event did not arrive");
            if want(&e) {
                return e;
            }
        }
    }
}

async fn join(s: &Server, nick: &str) -> Client {
    join_as(s, nick, &ClientKey::ephemeral().unwrap()).await
}

async fn join_as(s: &Server, nick: &str, key: &ClientKey) -> Client {
    let conn = connect(s).await;
    let (send, recv, welcome) = hello(&conn, nick, key).await.unwrap();
    Client {
        conn,
        send,
        recv,
        welcome,
    }
}

fn voice(seq: u32) -> Bytes {
    let mut out = Vec::new();
    ClientVoice {
        stream_epoch: 1,
        sequence: seq,
        timestamp: seq.wrapping_mul(teamsay_protocol::FRAME_SAMPLES),
        payload: &[0xAB; 80],
    }
    .encode(&mut out);
    out.into()
}

/// A message as the server sees it: nothing it could read, and a key for each of `to`.
fn chat(target: ChatTarget, to: &[u32]) -> Request {
    Request::Chat {
        target,
        counter: 1,
        body: vec![7; 20],
        keys: to.iter().map(|id| (*id, [*id as u8; 48])).collect(),
    }
}

async fn recv(c: &Connection) -> Option<(u32, u32)> {
    let dg = tokio::time::timeout(Duration::from_millis(300), c.read_datagram())
        .await
        .ok()?
        .ok()?;
    let v = ServerVoice::decode(&dg).expect("relay sends valid server packets");
    Some((v.sender_id, v.sequence))
}

async fn wait_peers(s: &Server, n: usize) {
    for _ in 0..200 {
        if s.relay.peer_count() == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("relay has {} users, expected {n}", s.relay.peer_count());
}

#[tokio::test]
async fn welcome_lists_channels_and_users_and_others_hear_of_the_join() {
    let s = start(config());
    let mut a = join(&s, "Алихан").await;
    assert_eq!(a.welcome.server_name, "Тест");
    let names: Vec<_> = a
        .welcome
        .channels
        .iter()
        .map(|c| c.settings.name.as_str())
        .collect();
    assert_eq!(names, ["Лобби", "Рейд"]);
    assert_eq!(a.welcome.users.len(), 1);
    assert_eq!(a.welcome.users[0].id, a.id());
    assert_eq!(a.welcome.users[0].channel, LOBBY);

    let b = join(&s, "Ерлан").await;
    assert_eq!(b.welcome.users.len(), 2);
    match a.state().await {
        Some(StateEvent::UserJoined(u)) => {
            assert_eq!(u.id, b.id());
            assert_eq!(u.nickname, "Ерлан");
        }
        e => panic!("expected UserJoined, got {e:?}"),
    }

    b.conn.close(0u32.into(), b"bye");
    let gone = a.expect(|e| matches!(e, StateEvent::UserLeft { .. })).await;
    assert_eq!(gone, left(b.id(), LeaveCause::Left));
    wait_peers(&s, 1).await;
}

#[tokio::test]
async fn refuses_taken_and_invalid_nicknames() {
    let s = start(config());
    let _a = join(&s, "Алихан").await;
    for (nick, reason) in [
        ("алихан", RefuseReason::NicknameTaken),
        ("  ", RefuseReason::NicknameInvalid),
        ("a\u{1b}b", RefuseReason::NicknameInvalid),
    ] {
        let conn = connect(&s).await;
        match hello(&conn, nick, &ClientKey::ephemeral().unwrap()).await {
            Err(TransportError::Refused(r)) => assert_eq!(r, reason, "{nick:?}"),
            other => panic!("{nick:?}: expected refusal, got {:?}", other.map(|v| v.2)),
        }
    }
    assert_eq!(s.relay.peer_count(), 1);
}

#[tokio::test]
async fn voice_reaches_only_the_senders_channel() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let b = join(&s, "b").await;
    let c = join(&s, "c").await;

    for seq in 0..5 {
        a.conn.send_datagram(voice(seq)).unwrap();
    }
    for listener in [&b, &c] {
        for seq in 0..5 {
            assert_eq!(recv(&listener.conn).await, Some((a.id(), seq)));
        }
    }
    assert_eq!(recv(&a.conn).await, None, "a sender never hears itself");

    // a moves to the raid channel: b and c no longer hear it.
    a.say(Request::Join { channel: RAID }).await;
    let moved = a
        .expect(|e| matches!(e, StateEvent::UserMoved { .. }))
        .await;
    assert_eq!(
        moved,
        StateEvent::UserMoved {
            user: a.id(),
            channel: RAID
        }
    );
    a.conn.send_datagram(voice(10)).unwrap();
    assert_eq!(recv(&b.conn).await, None);
    assert_eq!(recv(&c.conn).await, None);
}

#[tokio::test]
async fn muted_senders_and_deafened_listeners_get_no_voice() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let c = join(&s, "c").await;

    a.say(Request::SetState {
        muted: true,
        deafened: false,
    })
    .await;
    b.expect(|e| matches!(e, StateEvent::UserState { muted: true, .. }))
        .await;
    a.conn.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&b.conn).await, None, "muted user is not relayed");

    a.say(Request::SetState {
        muted: false,
        deafened: false,
    })
    .await;
    b.say(Request::SetState {
        muted: false,
        deafened: true,
    })
    .await;
    a.expect(|e| matches!(e, StateEvent::UserState { deafened: true, .. }))
        .await;
    a.conn.send_datagram(voice(2)).unwrap();
    assert_eq!(recv(&c.conn).await, Some((a.id(), 2)));
    assert_eq!(recv(&b.conn).await, None, "deafened user gets nothing");
}

#[tokio::test]
async fn channel_chat_stays_in_the_channel_and_server_chat_reaches_all() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let mut c = join(&s, "c").await;
    c.say(Request::Join { channel: RAID }).await;
    for x in [&mut a, &mut b, &mut c] {
        x.expect(|e| matches!(e, StateEvent::UserMoved { .. }))
            .await;
    }

    let all = [a.id(), b.id(), c.id()];
    a.say(chat(ChatTarget::Channel, &all)).await;
    let from = a.id();
    // Everybody gets only their own key.
    let want = |to: u32| ServerMsg::Chat {
        from,
        target: ChatTarget::Channel,
        counter: 1,
        body: vec![7; 20],
        key: [to as u8; 48],
    };
    assert_eq!(a.event().await, Some(want(a.id())), "echo to the sender");
    assert_eq!(b.event().await, Some(want(b.id())));
    assert_eq!(c.event().await, None, "other channel does not see it");

    c.say(chat(ChatTarget::Server, &all)).await;
    for x in [&mut a, &mut b, &mut c] {
        assert!(matches!(
            x.event().await,
            Some(ServerMsg::Chat {
                target: ChatTarget::Server,
                ..
            })
        ));
    }
}

#[tokio::test]
async fn voice_keys_reach_only_the_channel() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let mut c = join(&s, "c").await;
    let other = &c.welcome.users.iter().find(|u| u.id == b.id()).unwrap();
    assert_ne!(other.identity, a.welcome.users[0].identity);
    c.say(Request::Join { channel: RAID }).await;
    for x in [&mut a, &mut b, &mut c] {
        x.expect(|e| matches!(e, StateEvent::UserMoved { .. }))
            .await;
    }
    let keys = [a.id(), b.id(), c.id(), 999].map(|id| (id, [id as u8; 48]));
    a.write(ClientMsg::VoiceKey {
        counter: 5,
        id: 2,
        keys: keys.to_vec(),
    })
    .await;
    let want = ServerMsg::VoiceKey {
        from: a.id(),
        counter: 5,
        id: 2,
        key: [b.id() as u8; 48],
    };
    assert_eq!(b.event().await, Some(want));
    assert_eq!(a.event().await, None);
    assert_eq!(c.event().await, None);
}

#[tokio::test]
async fn no_voice_before_hello() {
    let s = start(config());
    let a = join(&s, "a").await;
    let raw = connect(&s).await;
    raw.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&a.conn).await, None);
}

#[tokio::test]
async fn forged_and_malformed_datagrams_are_dropped() {
    let s = start(config());
    let a = join(&s, "a").await;
    let b = join(&s, "b").await;

    // A client packet dressed up as a relayed one, naming someone else as sender.
    let mut forged = Vec::new();
    ServerVoice {
        stream_epoch: 1,
        sender_id: 999,
        sequence: 7,
        timestamp: 0,
        payload: &[1, 2, 3],
    }
    .encode(&mut forged);
    a.conn.send_datagram(forged.into()).unwrap();
    a.conn
        .send_datagram(Bytes::from_static(&[0x01, 0x09, 0, 0]))
        .unwrap(); // bad version
    a.conn.send_datagram(Bytes::from_static(&[0x01])).unwrap(); // truncated
    a.conn.send_datagram(voice(42)).unwrap();

    assert_eq!(recv(&b.conn).await, Some((a.id(), 42)));
    assert_eq!(recv(&b.conn).await, None);
}

#[tokio::test]
async fn rate_limit_caps_frames_per_second() {
    let s = start(RelayConfig {
        max_packets_per_sec: 20,
        ..config()
    });
    let a = join(&s, "a").await;
    let b = join(&s, "b").await;

    for seq in 0..200 {
        // Ignore local send-buffer drops; the cap is what is under test.
        let _ = a.conn.send_datagram(voice(seq));
    }
    let mut got = 0;
    while recv(&b.conn).await.is_some() {
        got += 1;
    }
    assert!((1..=20).contains(&got), "relayed {got} frames, cap is 20/s");
}

#[tokio::test]
async fn refuses_connections_beyond_capacity() {
    let s = start(RelayConfig {
        max_peers: 1,
        ..config()
    });
    let _a = join(&s, "a").await;

    let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    assert!(
        teamsay_transport::connect(&ep, s.addr, "localhost", s.pin)
            .await
            .is_err()
    );
    assert_eq!(s.relay.peer_count(), 1);
}

/// Sends one frame and reads the server's answer, for handshakes built by hand.
async fn exchange(send: &mut SendStream, recv: &mut RecvStream, msg: &ClientMsg) -> ServerMsg {
    let mut f = Vec::new();
    msg.encode_frame(&mut f);
    write_frames(send, &f).await.unwrap();
    let mut body = Vec::new();
    assert!(read_frame(recv, &mut body).await.unwrap());
    ServerMsg::decode(&body).unwrap()
}

#[tokio::test]
async fn same_key_keeps_its_id_and_a_new_session_replaces_the_old() {
    let s = start(config());
    let key = ClientKey::ephemeral().unwrap();
    let a = join_as(&s, "Айдин", &key).await;
    let mut b = join(&s, "Ерлан").await;
    assert_ne!(a.id(), b.id());

    // Same identity again (e.g. reconnect after a dead connection), new nickname.
    let a2 = join_as(&s, "Айдин-2", &key).await;
    assert_eq!(a2.id(), a.id());
    tokio::time::timeout(Duration::from_secs(1), a.conn.closed())
        .await
        .expect("old session is closed");
    b.expect(|e| *e == left(a.id(), LeaveCause::Left)).await;
    let joined = b.expect(|e| matches!(e, StateEvent::UserJoined(_))).await;
    assert!(
        matches!(joined, StateEvent::UserJoined(u) if u.id == a.id() && u.nickname == "Айдин-2")
    );
    wait_peers(&s, 2).await;
    // The old session ending must not remove the new one.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.relay.peer_count(), 2);
}

#[tokio::test]
async fn invalid_signatures_are_refused() {
    let s = start(config());
    let key = ClientKey::ephemeral().unwrap();
    let other = ClientKey::ephemeral().unwrap();
    // (whose key is claimed, who signs, which TLS exporter is signed)
    for (claimed, signer, wrong_session) in [(&key, &key, true), (&key, &other, false)] {
        let conn = connect(&s).await;
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let hello = ClientMsg::Hello {
            version: teamsay_protocol::control::CONTROL_VERSION,
            nickname: "mallory".into(),
            public_key: claimed.public_key(),
            card: teamsay_transport::seal::Sealer::new(claimed, &s.pin)
                .unwrap()
                .card(),
        };
        let ServerMsg::Challenge { nonce } = exchange(&mut send, &mut recv, &hello).await else {
            panic!("expected a challenge");
        };
        let exporter = if wrong_session {
            [0; 32]
        } else {
            teamsay_transport::auth::exporter(&conn).unwrap()
        };
        let auth = ClientMsg::Authenticate {
            password: Password::default(),
            signature: signer.sign_challenge(&exporter, &nonce),
        };
        assert_eq!(
            exchange(&mut send, &mut recv, &auth).await,
            ServerMsg::Refused {
                reason: RefuseReason::AuthFailed
            }
        );
    }
    assert_eq!(s.relay.peer_count(), 0);
}

#[tokio::test]
async fn other_protocol_versions_are_refused_as_mismatch() {
    let s = start(config());
    let conn = connect(&s).await;
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    // A version 1 Hello: tag, version, nickname, no public key.
    let v1 = [0, 0, 0, 6, 0x01, 0, 1, 0, 1, b'a'];
    write_frames(&mut send, &v1).await.unwrap();
    let mut body = Vec::new();
    assert!(read_frame(&mut recv, &mut body).await.unwrap());
    assert_eq!(
        ServerMsg::decode(&body).unwrap(),
        ServerMsg::Refused {
            reason: RefuseReason::VersionMismatch
        }
    );
}

#[tokio::test]
async fn every_request_gets_a_reply_with_its_id() {
    let s = start(config());
    let mut a = join(&s, "a").await;

    let (events, result) = a.ask(7, Request::Join { channel: RAID }).await;
    assert_eq!(result, Ok(()));
    assert!(
        matches!(
            events[..],
            [ServerMsg::Event {
                event: StateEvent::UserMoved { channel: RAID, .. },
                ..
            }]
        ),
        "the event precedes the reply: {events:?}"
    );
    // Already there: fine, but nothing to announce.
    let same = a.ask(8, Request::Join { channel: RAID }).await;
    assert_eq!(same, (vec![], Ok(())));
    let unknown = a.ask(9, Request::Join { channel: 99 }).await;
    assert_eq!(unknown, (vec![], Err(ErrorCode::UnknownChannel)));
    for body in [
        vec![],
        vec![0; teamsay_protocol::control::MAX_CHAT_BODY + 1],
    ] {
        let bad = Request::Chat {
            target: ChatTarget::Server,
            counter: 1,
            body,
            keys: vec![(a.id(), [0; 48])],
        };
        let bad = a.ask(10, bad).await;
        assert_eq!(bad, (vec![], Err(ErrorCode::InvalidText)));
    }
}

#[tokio::test]
async fn requests_over_the_limit_are_refused_but_pings_still_answered() {
    let s = start(RelayConfig {
        max_control_per_sec: 2,
        ..config()
    });
    let mut a = join(&s, "a").await;
    let mut limited = 0;
    for id in 1..=10 {
        match a.ask(id, Request::Join { channel: LOBBY }).await.1 {
            Ok(()) => {}
            Err(ErrorCode::RateLimited) => limited += 1,
            Err(e) => panic!("unexpected {e:?}"),
        }
    }
    assert!(limited > 0);
    a.write(ClientMsg::Ping { token: 77 }).await;
    assert_eq!(a.message().await, Some(ServerMsg::Pong { token: 77 }));
}

#[tokio::test]
async fn revisions_have_no_gaps_and_a_snapshot_matches_them() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    assert_eq!(b.welcome.revision, a.welcome.revision + 1);
    let c = join(&s, "c").await;
    assert_eq!(b.ask(1, Request::Join { channel: RAID }).await.1, Ok(()));
    // Channel chat that a does not get must not look like a missed event.
    let raid = chat(ChatTarget::Channel, &[a.id(), b.id()]);
    assert_eq!(b.ask(2, raid).await.1, Ok(()));
    let (muted, deafened) = (true, false);
    assert_eq!(
        b.ask(3, Request::SetState { muted, deafened }).await.1,
        Ok(())
    );
    c.conn.close(0u32.into(), b"bye");
    a.expect(|e| matches!(e, StateEvent::UserJoined(_))).await;

    let mut last = a.welcome.revision + 1;
    while let Some(m) = a.event().await {
        let ServerMsg::Event { revision, .. } = m else {
            panic!("unexpected {m:?}");
        };
        assert_eq!(revision, last + 1);
        last = revision;
    }
    // b and c joined, b moved, b muted, c left.
    assert_eq!(last, a.welcome.revision + 5);

    let (before, result) = a.ask(4, Request::Snapshot).await;
    assert_eq!(result, Ok(()));
    let [ServerMsg::Snapshot(snap)] = &before[..] else {
        panic!("expected a snapshot, got {before:?}");
    };
    assert_eq!(snap.revision, last);
    assert_eq!(snap.channels, a.welcome.channels);
    let ids: Vec<_> = snap.users.iter().map(|u| u.id).collect();
    assert_eq!(ids, [a.id(), b.id()]);
    assert_eq!((snap.users[1].channel, snap.users[1].muted), (RAID, true));
}

fn left(user: u32, cause: LeaveCause) -> StateEvent {
    StateEvent::UserLeft { user, cause }
}

fn claim(token: &str) -> Request {
    Request::ClaimOwner {
        token: OwnerToken(token.into()),
    }
}

#[tokio::test]
async fn only_roles_that_allow_it_manage_channels() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let s = start_with(config(), store);
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let create = |name: &str| Request::CreateChannel {
        settings: ChannelSettings::named(name),
        password: Password::default(),
    };

    for r in [
        create("x"),
        Request::EditChannel {
            channel: RAID,
            settings: ChannelSettings::named("x"),
            password: None,
        },
        Request::MoveChannel {
            channel: RAID,
            to: 0,
        },
        Request::DeleteChannel { channel: RAID },
    ] {
        assert_eq!(a.ask(1, r).await.1, Err(ErrorCode::Forbidden));
    }
    let wrong = a.ask(2, claim("wrong")).await.1;
    assert_eq!(wrong, Err(ErrorCode::InvalidToken));
    assert_eq!(a.ask(3, claim(&token)).await.1, Ok(()));
    let user = a.id();
    assert_eq!(
        b.state().await,
        Some(StateEvent::UserRole {
            user,
            role: RoleId::OWNER
        })
    );
    let used = b.ask(4, claim(&token)).await.1;
    assert_eq!(used, Err(ErrorCode::InvalidToken));

    assert_eq!(a.ask(5, create(" Новый ")).await.1, Ok(()));
    let Some(StateEvent::ChannelCreated(new)) = b.state().await else {
        panic!("expected ChannelCreated");
    };
    assert_eq!(new.settings.name, "Новый");
    let taken = a.ask(6, create("новый")).await.1;
    assert_eq!(taken, Err(ErrorCode::NameTaken));

    // b sits in the channel being deleted and is moved out first.
    assert_eq!(b.ask(7, Request::Join { channel: new.id }).await.1, Ok(()));
    let delete = Request::DeleteChannel { channel: new.id };
    let (events, result) = a.ask(8, delete).await;
    assert_eq!(result, Ok(()));
    let events: Vec<_> = events
        .into_iter()
        .filter_map(|m| match m {
            ServerMsg::Event { event, .. } => Some(event),
            _ => None,
        })
        .collect();
    let moved = |channel| StateEvent::UserMoved {
        user: b.id(),
        channel,
    };
    assert_eq!(
        events,
        [
            moved(new.id),
            moved(LOBBY),
            StateEvent::ChannelDeleted { channel: new.id }
        ]
    );
    let gone = b.ask(9, Request::Join { channel: new.id }).await.1;
    assert_eq!(gone, Err(ErrorCode::UnknownChannel));

    let c = join(&s, "c").await;
    assert_eq!(c.welcome.channels.len(), 2);
    let roles: Vec<_> = c.welcome.users.iter().map(|u| u.role).collect();
    assert_eq!(roles, [RoleId::OWNER, RoleId::MEMBER, RoleId::MEMBER]);
}

#[tokio::test]
async fn channels_and_roles_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("teamsay-relay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    let _ = std::fs::remove_file(&path);
    let key = ClientKey::ephemeral().unwrap();
    {
        let s = start_with(config(), Store::open(&path).unwrap());
        // As the command line does: a second connection to the live database.
        let token = Store::open(&path)
            .unwrap()
            .new_owner_token(Duration::from_secs(60))
            .unwrap();
        let mut a = join_as(&s, "a", &key).await;
        assert_eq!(a.ask(1, claim(&token)).await.1, Ok(()));
        let rename = Request::EditChannel {
            channel: RAID,
            settings: ChannelSettings::named("Босс"),
            password: None,
        };
        assert_eq!(a.ask(2, rename).await.1, Ok(()));
        let delete = Request::DeleteChannel { channel: LOBBY };
        assert_eq!(a.ask(3, delete).await.1, Ok(()));
    }
    // The configured channels do not come back.
    let s = start_with(config(), Store::open(&path).unwrap());
    let a = join_as(&s, "a", &key).await;
    let names: Vec<_> = a
        .welcome
        .channels
        .iter()
        .map(|c| c.settings.name.as_str())
        .collect();
    assert_eq!(names, ["Босс"]);
    assert_eq!(
        (a.welcome.users[0].role, a.welcome.users[0].channel),
        (RoleId::OWNER, RAID)
    );
}

#[tokio::test]
async fn an_afk_channel_is_silent_and_a_full_one_closed() {
    let (s, mut a) = owned().await;
    let mut b = join(&s, "b").await;
    let mut c = join(&s, "c").await;
    let raid = |limit, afk| Request::EditChannel {
        channel: RAID,
        settings: ChannelSettings {
            limit,
            afk,
            ..ChannelSettings::named("Рейд")
        },
        password: None,
    };
    let enter = Request::Join { channel: RAID };
    assert_eq!(a.ask(1, raid(1, true)).await.1, Ok(()));
    assert_eq!(b.ask(2, enter.clone()).await.1, Ok(()));
    let full = c.ask(3, enter.clone()).await.1;
    assert_eq!(full, Err(ErrorCode::ChannelFull));
    // The owner makes the rules.
    assert_eq!(a.ask(4, enter).await.1, Ok(()));

    a.conn.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&b.conn).await, None);
    assert_eq!(a.ask(5, raid(1, false)).await.1, Ok(()));
    a.conn.send_datagram(voice(2)).unwrap();
    assert!(recv(&b.conn).await.is_some());

    let first = Request::MoveChannel {
        channel: RAID,
        to: 0,
    };
    assert_eq!(a.ask(6, first).await.1, Ok(()));
    // The first channel is full: the next one takes the newcomer.
    let d = join(&s, "d").await;
    let order: Vec<_> = d.welcome.channels.iter().map(|c| c.id).collect();
    assert_eq!(order, [RAID, LOBBY]);
    let me = d.welcome.users.iter().find(|u| u.id == d.id()).unwrap();
    assert_eq!(me.channel, LOBBY);
}

#[tokio::test]
async fn a_server_password_is_asked_once_until_it_changes() {
    let (s, mut a) = owned().await;
    let (inside, outside) = (
        ClientKey::ephemeral().unwrap(),
        ClientKey::ephemeral().unwrap(),
    );
    let b = join_as(&s, "b", &inside).await;
    let lock = |p: &str| Request::SetServerPassword {
        password: Password(p.into()),
    };
    assert!(!a.welcome.locked);
    let (events, set) = a.ask(1, lock("one")).await;
    assert_eq!(set, Ok(()));
    assert!(matches!(
        events.last(),
        Some(ServerMsg::Event {
            event: StateEvent::ServerLocked { locked: true },
            ..
        })
    ));
    drop(b);
    wait_peers(&s, 1).await;

    let try_with = async |key: &ClientKey, p: &str| {
        let conn = connect(&s).await;
        let card = teamsay_transport::seal::Sealer::new(key, &s.pin)
            .unwrap()
            .card();
        let r = hello_with(&conn, "x", key, &Password(p.into()), card).await;
        r.map(|v| (v.2, conn))
    };
    let refused = |r: Result<_, TransportError>| match r.map(|(w, _): (Welcome, Connection)| w) {
        Err(TransportError::Refused(r)) => r,
        r => panic!("expected a refusal, got {r:?}"),
    };
    let needed = RefuseReason::PasswordNeeded;
    // Who was online stays welcome, others need it once.
    assert!(try_with(&inside, "").await.is_ok());
    wait_peers(&s, 1).await;
    assert_eq!(refused(try_with(&outside, "").await), needed);
    assert_eq!(refused(try_with(&outside, "two").await), needed);
    let (w, conn) = try_with(&outside, "one").await.unwrap();
    assert!(w.locked);
    drop(conn);
    wait_peers(&s, 1).await;
    assert!(try_with(&outside, "").await.is_ok());
    wait_peers(&s, 1).await;

    assert_eq!(a.ask(2, lock("two")).await.1, Ok(()));
    assert_eq!(refused(try_with(&outside, "one").await), needed);
    assert_eq!(a.ask(3, lock("")).await.1, Ok(()));
    assert!(try_with(&outside, "").await.is_ok());
}

#[tokio::test]
async fn a_channel_password_is_asked_once_until_it_changes() {
    let (s, mut a) = owned().await;
    let mut b = join(&s, "b").await;
    let lock = |password: &str| Request::EditChannel {
        channel: RAID,
        settings: ChannelSettings::named("Рейд"),
        password: Some(Password(password.into())),
    };
    let go = |channel| Request::Join { channel };
    let enter = |password: &str| Request::Enter {
        channel: RAID,
        password: Password(password.into()),
    };
    let wrong = Err(ErrorCode::WrongPassword);
    assert_eq!(a.ask(1, lock("one")).await.1, Ok(()));
    let Some(StateEvent::ChannelChanged(c)) = b.state().await else {
        panic!("expected ChannelChanged");
    };
    assert!(c.locked);

    assert_eq!(b.ask(1, go(RAID)).await.1, wrong);
    assert_eq!(b.ask(2, enter("two")).await.1, wrong);
    // Guessing is slow.
    let again = b.ask(3, enter("one")).await.1;
    assert_eq!(again, Err(ErrorCode::RateLimited));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(b.ask(4, enter("one")).await.1, Ok(()));
    assert_eq!(b.ask(5, go(LOBBY)).await.1, Ok(()));
    assert_eq!(b.ask(6, go(RAID)).await.1, Ok(()));

    // Who is inside when it changes stays admitted, others are not.
    assert_eq!(a.ask(2, lock("two")).await.1, Ok(()));
    assert_eq!(b.ask(7, go(LOBBY)).await.1, Ok(()));
    assert_eq!(b.ask(8, go(RAID)).await.1, Ok(()));
    assert_eq!(b.ask(9, go(LOBBY)).await.1, Ok(()));
    assert_eq!(a.ask(3, lock("three")).await.1, Ok(()));
    assert_eq!(b.ask(10, go(RAID)).await.1, wrong);

    // The owner needs none; nobody does once it is gone.
    assert_eq!(a.ask(4, go(RAID)).await.1, Ok(()));
    assert_eq!(a.ask(5, lock("")).await.1, Ok(()));
    assert_eq!(b.ask(11, go(RAID)).await.1, Ok(()));
}

#[tokio::test]
async fn a_role_decides_where_one_may_go_speak_and_write() {
    let (s, mut a) = owned().await;
    let mut b = join(&s, "b").await;
    let user = b.welcome.user_id;
    let go = |channel| Request::Join { channel };
    let forbidden = Err(ErrorCode::Forbidden);
    // Only for moderators: whoever is inside and is none has to leave.
    assert_eq!(b.ask(1, go(RAID)).await.1, Ok(()));
    let only = |access: Option<Vec<RoleId>>| Request::EditChannel {
        channel: RAID,
        settings: ChannelSettings {
            access,
            ..ChannelSettings::named("Рейд")
        },
        password: None,
    };
    let staff = only(Some(vec![RoleId::MODERATOR]));
    let set = a.ask(1, staff).await.1;
    assert_eq!(set, Ok(()));
    let out = StateEvent::UserMoved {
        user,
        channel: LOBBY,
    };
    assert!(matches!(
        b.state().await,
        Some(StateEvent::ChannelChanged(_))
    ));
    assert_eq!(b.state().await, Some(out.clone()));
    assert_eq!(b.ask(2, go(RAID)).await.1, forbidden);
    // Those who manage channels go anywhere.
    assert_eq!(a.ask(2, go(RAID)).await.1, Ok(()));

    let role = |role| Request::SetRole { user, role };
    assert_eq!(a.ask(3, role(RoleId::MODERATOR)).await.1, Ok(()));
    assert_eq!(b.ask(3, go(RAID)).await.1, Ok(()));
    assert_eq!(a.ask(4, role(RoleId::MEMBER)).await.1, Ok(()));
    while b.state().await.expect("not moved out") != out {}

    // A role that only listens and reads, for everyone new.
    let quiet = RoleSettings {
        name: "Listener".into(),
        ..RoleSettings::default()
    };
    let (events, made) = a.ask(5, Request::CreateRole(quiet)).await;
    assert_eq!(made, Ok(()));
    let Some(ServerMsg::Event {
        event: StateEvent::RolesChanged(roles),
        ..
    }) = events.last()
    else {
        panic!("expected RolesChanged, got {events:?}");
    };
    let quiet = roles.list.last().unwrap().id;
    let default = Request::SetDefaultRole { role: quiet };
    assert_eq!(a.ask(6, default).await.1, Ok(()));
    assert_eq!(a.ask(7, go(LOBBY)).await.1, Ok(()));
    while !matches!(b.state().await.unwrap(), StateEvent::RolesChanged(r) if r.default == quiet) {}
    let say = chat(ChatTarget::Server, &[a.id(), b.id()]);
    assert_eq!(b.ask(4, say.clone()).await.1, forbidden);
    b.conn.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&a.conn).await, None);
    assert_eq!(a.ask(8, role(RoleId::MEMBER)).await.1, Ok(()));
    assert_eq!(b.ask(5, say).await.1, Ok(()));
    b.conn.send_datagram(voice(2)).unwrap();
    assert!(recv(&a.conn).await.is_some());
    assert_eq!(join(&s, "c").await.welcome.users[2].role, quiet);
}

/// A server with an owner who has just connected.
async fn owned() -> (Server, Client) {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let s = start_with(config(), store);
    let mut owner = join(&s, "owner").await;
    assert_eq!(owner.ask(1, claim(&token)).await.1, Ok(()));
    (s, owner)
}

/// The code and reason with which the server closed the connection.
async fn closed(c: &Client) -> (u32, String) {
    let e = tokio::time::timeout(Duration::from_secs(1), c.conn.closed())
        .await
        .expect("connection stays open");
    match e {
        ConnectionError::ApplicationClosed(c) => (
            u32::try_from(c.error_code.into_inner()).unwrap(),
            String::from_utf8(c.reason.to_vec()).unwrap(),
        ),
        e => panic!("unexpected {e:?}"),
    }
}

#[tokio::test]
async fn roles_are_given_from_above_only() {
    let (s, mut owner) = owned().await;
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let set = |user, role| Request::SetRole { user, role };
    for role in [RoleId::MODERATOR, RoleId::ADMIN, RoleId::OWNER] {
        let r = a.ask(1, set(a.id(), role)).await.1;
        assert_eq!(r, Err(ErrorCode::Forbidden), "{role:?} for oneself");
    }

    let give = owner.ask(2, set(a.id(), RoleId::ADMIN)).await.1;
    assert_eq!(give, Ok(()));
    let user = a.id();
    let role = RoleId::ADMIN;
    b.expect(|e| *e == StateEvent::UserRole { user, role })
        .await;
    for (user, role) in [(b.id(), RoleId::ADMIN), (owner.id(), RoleId::MEMBER)] {
        assert_eq!(a.ask(2, set(user, role)).await.1, Err(ErrorCode::Forbidden));
    }
    assert_eq!(a.ask(3, set(b.id(), RoleId::MODERATOR)).await.1, Ok(()));

    // Ownership is handed over; the previous owner keeps an administrator's rights.
    assert_eq!(owner.ask(3, set(a.id(), RoleId::OWNER)).await.1, Ok(()));
    let back = owner.ask(4, set(a.id(), RoleId::MEMBER)).await.1;
    assert_eq!(back, Err(ErrorCode::Forbidden));
    let c = join(&s, "c").await;
    let roles: Vec<_> = c.welcome.users.iter().map(|u| u.role).collect();
    let want = [
        RoleId::ADMIN,
        RoleId::OWNER,
        RoleId::MODERATOR,
        RoleId::MEMBER,
    ];
    assert_eq!(roles, want);
}

#[tokio::test]
async fn a_server_mute_silences_and_survives_a_reconnect() {
    let (s, mut owner) = owned().await;
    let key = ClientKey::ephemeral().unwrap();
    let mut a = join_as(&s, "a", &key).await;
    let user = a.id();
    let mute = |muted| Request::SetServerMute { user, muted };
    let own = a.ask(1, mute(true)).await.1;
    assert_eq!(own, Err(ErrorCode::Forbidden));

    assert_eq!(owner.ask(2, mute(true)).await.1, Ok(()));
    a.expect(|e| *e == StateEvent::UserServerMuted { user, muted: true })
        .await;
    // Neither the user's own state nor a new session lifts it.
    let (muted, deafened) = (false, false);
    let state = a.ask(2, Request::SetState { muted, deafened }).await.1;
    assert_eq!(state, Ok(()));
    a.conn.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&owner.conn).await, None);
    let lift = a.ask(3, mute(false)).await.1;
    assert_eq!(lift, Err(ErrorCode::Forbidden));
    drop(a);
    let a = join_as(&s, "a", &key).await;
    assert!(
        a.welcome
            .users
            .iter()
            .any(|u| u.id == user && u.server_muted)
    );
    a.conn.send_datagram(voice(2)).unwrap();
    assert_eq!(recv(&owner.conn).await, None);

    assert_eq!(owner.ask(3, mute(false)).await.1, Ok(()));
    a.conn.send_datagram(voice(3)).unwrap();
    assert_eq!(recv(&owner.conn).await, Some((user, 3)));
}

#[tokio::test]
async fn a_kicked_user_is_told_why_and_may_return() {
    let (s, mut owner) = owned().await;
    let key = ClientKey::ephemeral().unwrap();
    let mut a = join_as(&s, "a", &key).await;
    let b = join(&s, "b").await;
    let kick = |user| Request::Kick {
        user,
        reason: " шум ".into(),
    };
    let r = a.ask(1, kick(b.id())).await.1;
    assert_eq!(r, Err(ErrorCode::Forbidden));
    let r = owner.ask(2, kick(owner.id())).await.1;
    assert_eq!(r, Err(ErrorCode::Forbidden));
    let r = owner.ask(3, kick(99)).await.1;
    assert_eq!(r, Err(ErrorCode::UnknownUser));

    let (events, r) = owner.ask(4, kick(a.id())).await;
    assert_eq!(r, Ok(()));
    assert!(
        events
            .iter()
            .any(|m| matches!(m, ServerMsg::Event { event, .. }
        if *event == left(a.id(), LeaveCause::Kicked)))
    );
    assert_eq!(closed(&a).await, (CLOSE_KICKED, "шум".into()));
    wait_peers(&s, 2).await;
    // Announced once: the ending of the old connection adds nothing.
    assert_eq!(owner.state().await, None);
    let again = join_as(&s, "a", &key).await;
    assert_eq!(again.id(), a.id());
}

#[tokio::test]
async fn a_banned_identity_is_refused_until_the_ban_is_lifted() {
    let (s, mut owner) = owned().await;
    let key = ClientKey::ephemeral().unwrap();
    let a = join_as(&s, "a", &key).await;
    let user = a.id();
    let ban = Request::Ban {
        user,
        minutes: 0,
        reason: "спам".into(),
    };
    let (events, r) = owner.ask(2, ban).await;
    assert_eq!(r, Ok(()));
    assert!(
        events
            .iter()
            .any(|m| matches!(m, ServerMsg::Event { event, .. }
        if *event == left(user, LeaveCause::Banned)))
    );
    assert_eq!(closed(&a).await, (CLOSE_BANNED, "спам".into()));

    // Another nickname does not help.
    let conn = connect(&s).await;
    match hello(&conn, "другой", &key).await {
        Err(TransportError::Refused(r)) => assert_eq!(r, RefuseReason::Banned { until: 0 }),
        r => panic!("expected a refusal, got {:?}", r.map(|v| v.2)),
    }
    let (before, r) = owner.ask(3, Request::ListBans { before: 0 }).await;
    assert_eq!(r, Ok(()));
    let bans = before.iter().find_map(|m| match m {
        ServerMsg::Bans { bans, .. } => Some(bans),
        _ => None,
    });
    let bans = bans.expect("the list precedes the reply");
    assert_eq!((bans[0].user, &*bans[0].reason), (user, "спам"));

    assert_eq!(owner.ask(4, Request::Unban { user }).await.1, Ok(()));
    assert_eq!(join_as(&s, "a", &key).await.id(), user);

    let (before, _) = owner.ask(5, Request::ListAudit { before: 0 }).await;
    let log = before.iter().find_map(|m| match m {
        ServerMsg::Audit { entries, .. } => Some(entries),
        _ => None,
    });
    let log: Vec<_> = log.expect("the log").iter().map(|e| e.action).collect();
    let want = [
        AuditAction::Unbanned,
        AuditAction::Banned,
        AuditAction::OwnerClaimed,
    ];
    assert_eq!(log, want);
}

#[tokio::test]
async fn members_see_neither_bans_nor_the_audit_log() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    for r in [
        Request::ListBans { before: 0 },
        Request::ListAudit { before: 0 },
        Request::Unban { user: 1 },
        Request::SetServerPassword {
            password: Password::default(),
        },
    ] {
        assert_eq!(a.ask(1, r).await, (vec![], Err(ErrorCode::Forbidden)));
    }
}

#[tokio::test]
async fn only_the_owner_updates_the_server() {
    use teamsay_protocol::control::upkeep::Ask;
    use teamsay_transport::control::upkeep;

    let dir = std::env::temp_dir().join(format!("teamsay-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = config();
    cfg.upkeep.request = dir.join("request");
    cfg.upkeep.status = dir.join("status");
    std::fs::write(&cfg.upkeep.status, "ok\n").unwrap();
    let request = cfg.upkeep.request.clone();
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let s = start_with(cfg, store);

    let mut a = join(&s, "a").await;
    assert_eq!(upkeep(&a.conn, Ask::Update).await, None);
    assert!(!request.exists());

    let claim = Request::ClaimOwner {
        token: OwnerToken(token),
    };
    assert_eq!(a.ask(1, claim).await.1, Ok(()));
    let about = upkeep(&a.conn, Ask::About).await.unwrap();
    assert_eq!(about.version, env!("CARGO_PKG_VERSION"));
    assert!(about.can_update && !about.busy);
    assert!(upkeep(&a.conn, Ask::Update).await.unwrap().busy);
    assert!(request.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_nickname_changes_at_once_for_everybody() {
    let s = start(config());
    let key = ClientKey::ephemeral().unwrap();
    let a = join_as(&s, "a", &key).await;
    let mut b = join(&s, "Bob").await;
    assert_eq!(rename(&a.conn, " Anna ").await, Some(Renamed::Done));
    let Some(StateEvent::UserJoined(u)) = b.state().await else {
        panic!("expected the user with the new nickname");
    };
    assert_eq!((u.id, &*u.nickname), (a.id(), "Anna"));

    // Not too often.
    assert_eq!(rename(&a.conn, "c").await, Some(Renamed::Refused));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(rename(&a.conn, "BOB").await, Some(Renamed::Taken));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(rename(&a.conn, "  ").await, Some(Renamed::Refused));
    // Whoever comes later sees it too, and the old one is free.
    let c = join(&s, "a").await;
    assert!(c.welcome.users.iter().any(|u| u.nickname == "Anna"));
}

#[tokio::test]
async fn a_character_is_chosen_and_seen_by_everybody() {
    let s = start(config());
    let key = ClientKey::ephemeral().unwrap();
    let mut a = join_as(&s, "a", &key).await;
    let mut b = join(&s, "b").await;
    a.expect(|e| matches!(e, StateEvent::UserJoined(_))).await;
    let seen = async |c: &teamsay_transport::quinn::Connection, mine| {
        faces(c, mine).await.expect("the server knows characters").0
    };
    assert_eq!(seen(&b.conn, None).await, []);

    let mine = (a.id(), 77);
    assert_eq!(seen(&a.conn, Some(77)).await, [mine]);
    // Told to everybody by an event in which nothing is new.
    let same = StateEvent::UserState {
        user: a.id(),
        muted: false,
        deafened: false,
    };
    assert_eq!(b.state().await, Some(same.clone()));
    assert_eq!(a.state().await, Some(same));
    assert_eq!(seen(&b.conn, None).await, [mine]);

    // One in a second; the same one again is no news.
    assert_eq!(seen(&a.conn, Some(78)).await, [mine]);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(seen(&a.conn, Some(77)).await, [mine]);
    assert_eq!(seen(&a.conn, Some(78)).await, [(a.id(), 78)]);

    // Kept for the next time, and only those who are here are told.
    a.conn.close(0u32.into(), b"");
    b.expect(|e| matches!(e, StateEvent::UserLeft { .. })).await;
    assert_eq!(seen(&b.conn, None).await, []);
    let a = join_as(&s, "a", &key).await;
    assert_eq!(seen(&b.conn, None).await, [(a.id(), 78)]);
}
