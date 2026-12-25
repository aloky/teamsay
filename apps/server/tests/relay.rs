//! Relay behaviour over real QUIC connections on localhost.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use teamsay_protocol::control::{
    AdminToken, ChatTarget, ClientMsg, ErrorCode, RefuseReason, Request, ServerMsg, StateEvent,
};
use teamsay_protocol::voice::{ClientVoice, ServerVoice};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_transport::TransportError;
use teamsay_transport::auth::ClientKey;
use teamsay_transport::control::{Welcome, hello, read_frame, write_frames};
use teamsay_transport::quinn::{Connection, RecvStream, SendStream};
use teamsay_transport::{Fingerprint, ServerIdentity};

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
            match self.message().await.expect("no reply") {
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
        let mut body = Vec::new();
        let got = tokio::time::timeout(
            Duration::from_millis(300),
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
    let names: Vec<_> = a.welcome.channels.iter().map(|c| c.name.as_str()).collect();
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
    let left = a.expect(|e| matches!(e, StateEvent::UserLeft { .. })).await;
    assert_eq!(left, StateEvent::UserLeft { user: b.id() });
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

    a.say(Request::Chat {
        target: ChatTarget::Channel,
        text: "  в лобби  ".into(),
    })
    .await;
    let want = ServerMsg::Chat {
        from: a.id(),
        target: ChatTarget::Channel,
        text: "в лобби".into(),
    };
    assert_eq!(a.event().await.as_ref(), Some(&want), "echo to the sender");
    assert_eq!(b.event().await.as_ref(), Some(&want));
    assert_eq!(c.event().await, None, "other channel does not see it");

    c.say(Request::Chat {
        target: ChatTarget::Server,
        text: "всем".into(),
    })
    .await;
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
    b.expect(|e| *e == StateEvent::UserLeft { user: a.id() })
        .await;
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
    for text in ["  ".to_owned(), "a\u{1b}b".into(), "я".repeat(1001)] {
        let target = ChatTarget::Server;
        let bad = a.ask(10, Request::Chat { target, text }).await;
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
    let (target, text) = (ChatTarget::Channel, "рейд".to_owned());
    assert_eq!(b.ask(2, Request::Chat { target, text }).await.1, Ok(()));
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

fn claim(token: &str) -> Request {
    Request::ClaimAdmin {
        token: AdminToken(token.into()),
    }
}

#[tokio::test]
async fn only_administrators_manage_channels() {
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_admin_token(Duration::from_secs(60)).unwrap();
    let s = start_with(config(), store);
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let create = |name: &str| Request::CreateChannel { name: name.into() };

    for r in [
        create("x"),
        Request::RenameChannel {
            channel: RAID,
            name: "x".into(),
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
        Some(StateEvent::UserAdmin { user, admin: true })
    );
    let used = b.ask(4, claim(&token)).await.1;
    assert_eq!(used, Err(ErrorCode::InvalidToken));

    assert_eq!(a.ask(5, create(" Новый ")).await.1, Ok(()));
    let Some(StateEvent::ChannelCreated(new)) = b.state().await else {
        panic!("expected ChannelCreated");
    };
    assert_eq!(new.name, "Новый");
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
    let flags: Vec<_> = c.welcome.users.iter().map(|u| u.admin).collect();
    assert_eq!(flags, [true, false, false]);
}

#[tokio::test]
async fn channels_and_administrators_survive_a_restart() {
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
            .new_admin_token(Duration::from_secs(60))
            .unwrap();
        let mut a = join_as(&s, "a", &key).await;
        assert_eq!(a.ask(1, claim(&token)).await.1, Ok(()));
        let (channel, name) = (RAID, "Босс".to_owned());
        let rename = Request::RenameChannel { channel, name };
        assert_eq!(a.ask(2, rename).await.1, Ok(()));
        let delete = Request::DeleteChannel { channel: LOBBY };
        assert_eq!(a.ask(3, delete).await.1, Ok(()));
    }
    // The configured channels do not come back.
    let s = start_with(config(), Store::open(&path).unwrap());
    let a = join_as(&s, "a", &key).await;
    let names: Vec<_> = a.welcome.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Босс"]);
    assert_eq!(
        (a.welcome.users[0].admin, a.welcome.users[0].channel),
        (true, RAID)
    );
}
