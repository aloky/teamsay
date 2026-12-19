//! Relay behaviour over real QUIC connections on localhost.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use teamsay_protocol::control::{ChatTarget, ClientMsg, RefuseReason, ServerMsg};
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
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = teamsay_transport::server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let relay = Relay::new(cfg, Store::open_in_memory().unwrap());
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

    async fn say(&mut self, msg: ClientMsg) {
        let mut f = Vec::new();
        msg.encode_frame(&mut f);
        write_frames(&mut self.send, &f).await.unwrap();
    }

    /// Next control event, or `None` after 300 ms of silence.
    async fn event(&mut self) -> Option<ServerMsg> {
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

    /// Skips events until one matches.
    async fn expect(&mut self, want: impl Fn(&ServerMsg) -> bool) -> ServerMsg {
        loop {
            let e = self.event().await.expect("expected event did not arrive");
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
    match a.event().await {
        Some(ServerMsg::UserJoined(u)) => {
            assert_eq!(u.id, b.id());
            assert_eq!(u.nickname, "Ерлан");
        }
        e => panic!("expected UserJoined, got {e:?}"),
    }

    b.conn.close(0u32.into(), b"bye");
    let left = a.expect(|e| matches!(e, ServerMsg::UserLeft { .. })).await;
    assert_eq!(left, ServerMsg::UserLeft { user: b.id() });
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
    a.say(ClientMsg::Join { channel: RAID }).await;
    let moved = a.expect(|e| matches!(e, ServerMsg::UserMoved { .. })).await;
    assert_eq!(
        moved,
        ServerMsg::UserMoved {
            user: a.id(),
            channel: RAID
        }
    );
    a.conn.send_datagram(voice(10)).unwrap();
    assert_eq!(recv(&b.conn).await, None);
    assert_eq!(recv(&c.conn).await, None);
    // Joining an unknown channel is ignored.
    a.say(ClientMsg::Join { channel: 99 }).await;
    assert_eq!(a.event().await, None);
}

#[tokio::test]
async fn muted_senders_and_deafened_listeners_get_no_voice() {
    let s = start(config());
    let mut a = join(&s, "a").await;
    let mut b = join(&s, "b").await;
    let c = join(&s, "c").await;

    a.say(ClientMsg::SetState {
        muted: true,
        deafened: false,
    })
    .await;
    b.expect(|e| matches!(e, ServerMsg::UserState { muted: true, .. }))
        .await;
    a.conn.send_datagram(voice(1)).unwrap();
    assert_eq!(recv(&b.conn).await, None, "muted user is not relayed");

    a.say(ClientMsg::SetState {
        muted: false,
        deafened: false,
    })
    .await;
    b.say(ClientMsg::SetState {
        muted: false,
        deafened: true,
    })
    .await;
    a.expect(|e| matches!(e, ServerMsg::UserState { deafened: true, .. }))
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
    c.say(ClientMsg::Join { channel: RAID }).await;
    for x in [&mut a, &mut b, &mut c] {
        x.expect(|e| matches!(e, ServerMsg::UserMoved { .. })).await;
    }

    a.say(ClientMsg::Chat {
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

    c.say(ClientMsg::Chat {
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
    b.expect(|e| *e == ServerMsg::UserLeft { user: a.id() })
        .await;
    let joined = b.expect(|e| matches!(e, ServerMsg::UserJoined(_))).await;
    assert!(
        matches!(joined, ServerMsg::UserJoined(u) if u.id == a.id() && u.nickname == "Айдин-2")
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
