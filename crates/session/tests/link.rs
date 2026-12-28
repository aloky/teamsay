//! The client session against a real server on localhost.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use teamsay_protocol::channel::Password;
use teamsay_protocol::control::{ChatTarget, ErrorCode, OwnerToken, Request, StateEvent};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_session::link::{Event, Link, Removed, Replaced, RequestError, Who};
use teamsay_session::pipeline::{Outgoing, Stats};
use teamsay_transport::auth::ClientKey;
use teamsay_transport::seal::is_genuine;
use teamsay_transport::{ServerIdentity, Trust, server_endpoint};

fn relay() -> Arc<Relay> {
    let cfg = RelayConfig {
        channels: vec!["Лобби".into(), "Рейд".into()],
        ..RelayConfig::default()
    };
    Relay::new(cfg, Store::open_in_memory().unwrap()).unwrap()
}

fn key() -> Arc<ClientKey> {
    Arc::new(ClientKey::ephemeral().unwrap())
}

async fn connect(addr: SocketAddr, id: &ServerIdentity, key: &Arc<ClientKey>) -> Link {
    connect_as(addr, id, "a", key).await
}

async fn connect_as(
    addr: SocketAddr,
    id: &ServerIdentity,
    nickname: &str,
    key: &Arc<ClientKey>,
) -> Link {
    Link::connect(
        &addr.to_string(),
        Trust::Pinned(id.fingerprint()),
        Who {
            nickname: nickname.into(),
            key: Arc::clone(key),
            password: Password::default(),
        },
        Arc::new(Stats::default()),
        || None,
        Arc::new(|| {}),
    )
    .await
    .unwrap()
}

async fn next(link: &Link) -> Event {
    next_within(link, Duration::from_secs(2)).await
}

async fn next_within(link: &Link, limit: Duration) -> Event {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Ok(e) = link.events.try_recv() {
            return e;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no event within {limit:?}");
}

#[tokio::test]
async fn requests_events_refusals_and_ping() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    tokio::spawn(relay().serve(ep));
    let link = connect(addr, &id, &key()).await;

    link.send(Request::Join { channel: 2 });
    match next(&link).await {
        Event::State(StateEvent::UserMoved { user, channel: 2 }) => {
            assert_eq!(user, link.welcome.user_id);
        }
        e => panic!("expected UserMoved, got {e:?}"),
    }

    link.send(Request::Join { channel: 99 });
    assert!(matches!(
        next(&link).await,
        Event::RequestFailed {
            request: Request::Join { channel: 99 },
            error: RequestError::Refused(ErrorCode::UnknownChannel),
        }
    ));

    link.send(Request::Snapshot);
    match next(&link).await {
        Event::Snapshot(s) => {
            assert_eq!(s.revision, link.welcome.revision + 1);
            assert_eq!(s.users[0].channel, 2);
        }
        e => panic!("expected Snapshot, got {e:?}"),
    }
    assert!(link.control_rtt().is_some(), "first ping is answered");
    link.disconnect();
}

/// Waits for the reconnect, then until the user is muted and back in channel 2.
async fn expect_restored(link: &Link, limit: Duration) {
    let deadline = Instant::now() + limit;
    let (mut reconnected, mut moved, mut muted) = (false, false, false);
    while !(reconnected && moved && muted) {
        match next_within(link, deadline.saturating_duration_since(Instant::now())).await {
            Event::Reconnecting { attempt, .. } => assert!(attempt > 0 && !reconnected),
            Event::Reconnected(w) => {
                assert_eq!(w.user_id, link.welcome.user_id, "identity is kept");
                reconnected = true;
            }
            Event::State(StateEvent::UserMoved { channel: 2, .. }) => moved = true,
            Event::State(StateEvent::UserState { muted: true, .. }) => muted = true,
            e => panic!("unexpected {e:?}"),
        }
    }
}

/// Joins channel 2 and mutes, so that there is something to restore.
async fn settle(link: &Link) {
    link.send(Request::Join { channel: 2 });
    assert!(matches!(next(link).await, Event::State(_)));
    let (muted, deafened) = (true, false);
    link.send(Request::SetState { muted, deafened });
    assert!(matches!(next(link).await, Event::State(_)));
}

#[tokio::test]
async fn a_restarted_server_gets_the_session_back() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let relay = relay();
    tokio::spawn(Arc::clone(&relay).serve(ep.clone()));
    let link = connect(addr, &id, &key()).await;
    settle(&link).await;

    ep.close(0u32.into(), b"restart");
    ep.wait_idle().await;
    drop(ep);
    assert!(matches!(
        next(&link).await,
        Event::Reconnecting { attempt: 1, .. }
    ));
    // Chat cannot wait for the connection: it is refused, not sent much later.
    link.say(ChatTarget::Server, "x".into());
    assert!(matches!(
        next(&link).await,
        Event::RequestFailed {
            error: RequestError::Disconnected,
            ..
        }
    ));
    let ep = loop {
        match server_endpoint(addr, &id) {
            Ok(ep) => break ep,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    tokio::spawn(relay.serve(ep));
    expect_restored(&link, Duration::from_secs(10)).await;
    link.disconnect();
}

#[tokio::test]
async fn a_session_replaced_by_the_same_user_does_not_fight_back() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    tokio::spawn(relay().serve(ep));
    let key = key();
    let old = connect(addr, &id, &key).await;
    let new = connect(addr, &id, &key).await;
    match next(&old).await {
        Event::Closed(e) => assert!(e.is::<Replaced>(), "{e:#}"),
        e => panic!("expected Closed, got {e:?}"),
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(new.events.try_recv().is_err(), "the new session stays");
}

#[tokio::test]
async fn a_kicked_client_does_not_come_back_by_itself() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let token = store.new_owner_token(Duration::from_secs(60)).unwrap();
    let relay = Relay::new(RelayConfig::default(), store).unwrap();
    tokio::spawn(Arc::clone(&relay).serve(ep));
    let a = connect_as(addr, &id, "a", &key()).await;
    let owner = connect_as(addr, &id, "owner", &key()).await;
    owner.send(Request::ClaimOwner {
        token: OwnerToken(token),
    });
    owner.send(Request::Kick {
        user: a.welcome.user_id,
        reason: "шум".into(),
    });
    let e = loop {
        match next(&a).await {
            Event::State(_) => {}
            Event::Closed(e) => break e,
            e => panic!("expected Closed, got {e:?}"),
        }
    };
    let want = Removed {
        banned: false,
        reason: "шум".into(),
    };
    assert_eq!(e.downcast_ref(), Some(&want));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(relay.peer_count(), 1);
}

/// Forwards datagrams between clients and `server`, or drops all while `down`.
async fn proxy(server: SocketAddr, down: Arc<AtomicBool>) -> SocketAddr {
    let front = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = front.local_addr().unwrap();
    tokio::spawn(async move {
        let mut backs: HashMap<SocketAddr, Arc<tokio::net::UdpSocket>> = HashMap::new();
        let mut buf = [0; 2048];
        loop {
            // Windows reports an earlier unreachable peer here; not our concern.
            let Ok((n, client)) = front.recv_from(&mut buf).await else {
                continue;
            };
            if let Entry::Vacant(slot) = backs.entry(client) {
                let back = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
                back.connect(server).await.unwrap();
                slot.insert(Arc::clone(&back));
                let (front, down) = (Arc::clone(&front), Arc::clone(&down));
                tokio::spawn(async move {
                    let mut buf = [0; 2048];
                    while let Ok(n) = back.recv(&mut buf).await {
                        if !down.load(Ordering::Relaxed) {
                            let _ = front.send_to(&buf[..n], client).await;
                        }
                    }
                });
            }
            if !down.load(Ordering::Relaxed) {
                let _ = backs[&client].send(&buf[..n]).await;
            }
        }
    });
    addr
}

/// PRD §13: recovery within 10 s after the network is back.
#[tokio::test]
async fn a_network_outage_is_survived() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let down = Arc::new(AtomicBool::new(false));
    let addr = proxy(ep.local_addr().unwrap(), Arc::clone(&down)).await;
    tokio::spawn(relay().serve(ep));
    let link = connect(addr, &id, &key()).await;
    settle(&link).await;

    down.store(true, Ordering::Relaxed);
    let lost = Instant::now();
    assert!(matches!(
        next_within(&link, Duration::from_secs(8)).await,
        Event::Reconnecting { attempt: 1, .. }
    ));
    println!("loss noticed after {:?}", lost.elapsed());
    // Long enough for the first attempt to be under way.
    tokio::time::sleep(Duration::from_secs(2)).await;
    down.store(false, Ordering::Relaxed);
    let back = Instant::now();
    expect_restored(&link, Duration::from_secs(10)).await;
    println!("restored {:?} after the network", back.elapsed());
    link.disconnect();
}

/// What `from` says until `to` hears it.
async fn heard(from: &Link, to: &mut Link, frame: &'static [u8]) -> bool {
    let incoming = to.incoming.as_ref().unwrap();
    while incoming.try_recv().is_ok() {}
    for sequence in 0..100 {
        let frame = Outgoing {
            epoch: 1,
            sequence,
            timestamp: sequence * 960,
            payload: frame.into(),
        };
        from.outgoing.send(frame).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        if let Ok(v) = incoming.try_recv() {
            assert_eq!(v.sender, from.welcome.user_id);
            assert_eq!(&v.payload[..], b"opus frame");
            return true;
        }
    }
    false
}

async fn next_chat(link: &Link) -> (u32, ChatTarget, String) {
    loop {
        match next(link).await {
            Event::Chat { from, target, text } => return (from, target, text),
            Event::State(_) => {}
            e => panic!("expected Chat, got {e:?}"),
        }
    }
}

#[tokio::test]
async fn voice_and_chat_arrive_through_the_encryption() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    tokio::spawn(relay().serve(ep));
    let mut a = connect_as(addr, &id, "a", &key()).await;
    let mut b = connect_as(addr, &id, "b", &key()).await;
    assert!(heard(&a, &mut b, b"opus frame").await);
    assert!(heard(&b, &mut a, b"opus frame").await);

    a.say(ChatTarget::Channel, "привет".into());
    let want = (a.welcome.user_id, ChatTarget::Channel, "привет".to_owned());
    assert_eq!(next_chat(&a).await, want);
    assert_eq!(next_chat(&b).await, want);

    // In another channel together: new keys.
    a.send(Request::Join { channel: 2 });
    b.send(Request::Join { channel: 2 });
    assert!(heard(&a, &mut b, b"opus frame").await);
    // Apart nobody hears, and only what is for the whole server can be read.
    a.send(Request::Join { channel: 1 });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!heard(&a, &mut b, b"opus frame").await);
    a.say(ChatTarget::Channel, "только мне".into());
    a.say(ChatTarget::Server, "всем".into());
    assert_eq!(next_chat(&b).await.2, "всем");
}

/// Somebody in the middle has a certificate of their own and passes everything on. They
/// cannot sign for the users, so these find each other's cards not genuine.
#[tokio::test]
async fn a_card_for_another_certificate_gets_nothing() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap();
    tokio::spawn(relay().serve(ep));
    let a = connect_as(addr, &id, "a", &key()).await;
    // `hello` signs for no server at all.
    let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    let conn = teamsay_transport::connect(&ep, addr, "localhost", id.fingerprint())
        .await
        .unwrap();
    let _control = teamsay_transport::control::hello(&conn, "b", &key())
        .await
        .unwrap();
    let Event::State(StateEvent::UserJoined(b)) = next(&a).await else {
        panic!("b has not joined");
    };
    let fingerprint = id.fingerprint();
    assert!(!is_genuine(&fingerprint, &b.identity, &b.card));
    for sequence in 0..50 {
        let frame = Outgoing {
            epoch: 1,
            sequence,
            timestamp: 0,
            payload: b"x"[..].into(),
        };
        a.outgoing.send(frame).await.unwrap();
    }
    let voice = tokio::time::timeout(Duration::from_millis(500), conn.read_datagram()).await;
    assert!(voice.is_err(), "voice was sent to them");
}
