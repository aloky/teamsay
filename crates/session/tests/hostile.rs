//! Clients on a server that reads, changes and repeats what it can (ADR-0031).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use teamsay_protocol::channel::{ChannelSettings, Password};
use teamsay_protocol::control::{
    CONTROL_VERSION, Channel, ChatTarget, ClientMsg, PublicKey, Request, SealCard, ServerMsg,
    Snapshot, User,
};
use teamsay_protocol::moderation::{RoleId, Roles};
use teamsay_protocol::voice::ClientVoice;
use teamsay_session::link::{Event, Link, Who};
use teamsay_session::pipeline::{Outgoing, Stats};
use teamsay_transport::auth::ClientKey;
use teamsay_transport::control::{read_frame, write_frames};
use teamsay_transport::quinn::{Connection, Endpoint, RecvStream, SendStream};
use teamsay_transport::seal::{Sealer, is_genuine, safety_code};
use teamsay_transport::{Fingerprint, ServerIdentity, Trust, server_endpoint};

const VOICE: &[u8] = b"this is what somebody says aloud";
const TEXT: &str = "this is what somebody writes";

struct Guest {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    key: PublicKey,
    card: SealCard,
}

async fn tell(send: &mut SendStream, msg: ServerMsg) {
    let mut out = Vec::new();
    msg.encode_frame(&mut out);
    let _ = write_frames(send, &out).await;
}

/// Lets anybody in, up to `Welcome`.
async fn let_in(ep: &Endpoint) -> Guest {
    let conn = teamsay_transport::accept(ep.accept().await.unwrap());
    let conn = conn.await.unwrap();
    let (mut send, mut recv) = conn.accept_bi().await.unwrap();
    let mut body = Vec::new();
    assert!(read_frame(&mut recv, &mut body).await.unwrap());
    let Ok(ClientMsg::Hello {
        public_key: key,
        card,
        ..
    }) = ClientMsg::decode(&body)
    else {
        panic!("no Hello");
    };
    tell(&mut send, ServerMsg::Challenge { nonce: [1; 32] }).await;
    assert!(read_frame(&mut recv, &mut body).await.unwrap());
    Guest {
        conn,
        send,
        recv,
        key,
        card,
    }
}

fn user(id: u32, identity: PublicKey, card: SealCard) -> User {
    User {
        id,
        nickname: format!("u{id}"),
        channel: 1,
        muted: false,
        deafened: false,
        server_muted: false,
        role: RoleId::MEMBER,
        identity,
        card,
    }
}

async fn welcome(send: &mut SendStream, user_id: u32, users: Vec<User>) {
    let snapshot = Snapshot {
        revision: 1,
        locked: false,
        roles: Roles::default(),
        channels: vec![Channel {
            id: 1,
            settings: ChannelSettings::named("Lobby"),
            locked: false,
        }],
        users,
    };
    let msg = ServerMsg::Welcome {
        version: CONTROL_VERSION,
        user_id,
        server_name: "x".into(),
        snapshot,
    };
    tell(send, msg).await;
}

fn listen() -> (Endpoint, SocketAddr, Fingerprint) {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    (ep, addr, id.fingerprint())
}

async fn link(addr: SocketAddr, nickname: &str) -> Link {
    let who = Who {
        nickname: nickname.into(),
        key: Arc::new(ClientKey::ephemeral().unwrap()),
        password: Password::default(),
    };
    let stats = Arc::new(Stats::default());
    let (address, wake) = (addr.to_string(), Arc::new(|| {}));
    Link::connect(&address, Trust::FirstUse, who, stats, || None, wake)
        .await
        .unwrap()
}

async fn talk(from: &Link, frames: u32) {
    for sequence in 0..frames {
        let frame = Outgoing {
            epoch: 1,
            sequence,
            timestamp: sequence * 960,
            payload: VOICE.into(),
        };
        from.outgoing.send(frame).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn pass_on(from: &mut RecvStream, to: &mut SendStream) {
    let mut buf = [0; 4096];
    while let Ok(Some(n)) = from.read(&mut buf).await {
        if to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

#[tokio::test]
async fn the_server_learns_nothing_and_cannot_change_or_repeat() {
    let (ep, addr, _) = listen();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        let (mut a, mut b) = (let_in(&ep).await, let_in(&ep).await);
        let users = vec![user(1, a.key, a.card), user(2, b.key, b.card)];
        welcome(&mut a.send, 1, users.clone()).await;
        welcome(&mut b.send, 2, users).await;
        let (from, to) = (a.conn.clone(), b.conn.clone());
        let heard = Arc::clone(&log);
        tokio::spawn(async move {
            while let Ok(d) = from.read_datagram().await {
                heard.lock().unwrap().extend_from_slice(&d);
                let mut out = Vec::new();
                let v = ClientVoice::decode(&d).unwrap();
                v.relay(1).encode(&mut out);
                // Changed in every part, then right, then again, then as somebody else.
                for at in [2, 8, 12, 16, 20, 24, out.len() - 1] {
                    let mut bad = out.clone();
                    // Not the sender: that is tried below.
                    bad[if at == 8 { 11 } else { at }] ^= 1;
                    let _ = to.send_datagram(bad.into());
                }
                let _ = to.send_datagram(out.clone().into());
                let _ = to.send_datagram(out.clone().into());
                v.relay(2).encode(&mut out);
                let _ = to.send_datagram(out.into());
            }
        });
        let mut body = Vec::new();
        while let Ok(true) = read_frame(&mut a.recv, &mut body).await {
            log.lock().unwrap().extend_from_slice(&body);
            match ClientMsg::decode(&body).unwrap() {
                ClientMsg::VoiceKey { counter, id, keys } => {
                    let key = keys.iter().find(|(to, _)| *to == 2).unwrap().1;
                    let msg = |id, key| ServerMsg::VoiceKey {
                        from: 1,
                        counter,
                        id,
                        key,
                    };
                    // One of the server's own first.
                    tell(&mut b.send, msg(id, [0; 48])).await;
                    tell(&mut b.send, msg(id, key)).await;
                }
                ClientMsg::Request {
                    request:
                        Request::Chat {
                            target,
                            counter,
                            body,
                            keys,
                        },
                    ..
                } => {
                    let key = keys.iter().find(|(to, _)| *to == 2).unwrap().1;
                    let msg = |target, body: &[u8]| ServerMsg::Chat {
                        from: 1,
                        target,
                        counter,
                        body: body.to_vec(),
                        key,
                    };
                    let mut bad = body.clone();
                    bad[0] ^= 1;
                    tell(&mut b.send, msg(target, &bad)).await;
                    // Said to the channel, shown as said to all.
                    tell(&mut b.send, msg(ChatTarget::Server, &body)).await;
                    tell(&mut b.send, msg(target, &body)).await;
                    tell(&mut b.send, msg(target, &body)).await;
                }
                _ => {}
            }
        }
    });
    let (a, b) = tokio::join!(link(addr, "a"), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        link(addr, "b").await
    });
    assert_eq!(b.welcome.user_id, 2);
    tokio::time::sleep(Duration::from_millis(100)).await;
    talk(&a, 100).await;
    a.say(ChatTarget::Channel, TEXT.into());
    tokio::time::sleep(Duration::from_millis(300)).await;

    let heard: Vec<_> = b.incoming.as_ref().unwrap().try_iter().collect();
    assert!(heard.iter().all(|v| v.sender == 1 && v.payload == VOICE));
    let mut order: Vec<_> = heard.iter().map(|v| v.sequence).collect();
    order.sort_unstable();
    order.dedup();
    assert_eq!(order.len(), heard.len(), "a frame was played twice");
    assert!(order.len() >= 95, "only {} of 100 frames", order.len());

    let events: Vec<_> = b.events.try_iter().collect();
    let read = |e: &&Event| matches!(e, Event::Chat { text, target: ChatTarget::Channel, .. } if text == TEXT);
    assert_eq!(events.iter().filter(read).count(), 1, "{events:?}");
    let lost = |e: &&Event| matches!(e, Event::ChatLost { .. });
    assert_eq!(events.iter().filter(lost).count(), 3, "{events:?}");

    let seen = seen.lock().unwrap();
    assert!(seen.len() > 100 * VOICE.len());
    assert!(!contains(&seen, &VOICE[..8]) && !contains(&seen, &TEXT.as_bytes()[..8]));
}

/// The limit of all this: a server, or somebody in its place on the first connection, can
/// invent the other person. Their card is genuine. Only the safety code shows it.
#[tokio::test]
async fn an_invented_person_is_shown_only_by_the_safety_code() {
    let (ep, addr, fingerprint) = listen();
    let invented = ClientKey::ephemeral().unwrap();
    let card = Sealer::new(&invented, &fingerprint).unwrap().card();
    let identity = invented.public_key();
    let real = ClientKey::ephemeral().unwrap().public_key();
    tokio::spawn(async move {
        let mut a = let_in(&ep).await;
        let users = vec![user(1, a.key, a.card), user(2, identity, card)];
        welcome(&mut a.send, 1, users).await;
        a.conn.closed().await;
    });
    let a = link(addr, "a").await;
    let other = a.welcome.users.iter().find(|u| u.id == 2).unwrap();
    assert!(is_genuine(&a.fingerprint, &other.identity, &other.card));
    let shown = safety_code(&a.identity, &other.identity);
    assert_ne!(shown, safety_code(&a.identity, &real));
}

/// Somebody in the middle who passes on what the user and the real server say.
#[tokio::test]
async fn who_only_passes_on_cannot_log_in_as_the_user() {
    use teamsay_server::relay::{Relay, RelayConfig};
    use teamsay_server::store::Store;
    let (server, server_addr, pin) = listen();
    let relay = Relay::new(RelayConfig::default(), Store::open_in_memory().unwrap()).unwrap();
    tokio::spawn(Arc::clone(&relay).serve(server));
    let (ep, addr, _) = listen();
    tokio::spawn(async move {
        let conn = teamsay_transport::accept(ep.accept().await.unwrap());
        let conn = conn.await.unwrap();
        let out = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
        let there = teamsay_transport::connect(&out, server_addr, "localhost", pin);
        let there = there.await.unwrap();
        let (mut back, mut from) = conn.accept_bi().await.unwrap();
        let (mut to, mut answer) = there.open_bi().await.unwrap();
        tokio::join!(pass_on(&mut from, &mut to), async {
            pass_on(&mut answer, &mut back).await;
            let _ = back.finish();
        })
    });
    let who = Who {
        nickname: "a".into(),
        key: Arc::new(ClientKey::ephemeral().unwrap()),
        password: Password::default(),
    };
    let stats = Arc::new(Stats::default());
    let (address, wake) = (addr.to_string(), Arc::new(|| {}));
    let started = Instant::now();
    let r = Link::connect(&address, Trust::FirstUse, who, stats, || None, wake).await;
    let e = r.err().expect("logged in through somebody else");
    assert!(format!("{e:#}").contains("AuthFailed"), "{e:#}");
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(relay.peer_count(), 0);
}
