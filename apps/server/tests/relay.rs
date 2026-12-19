//! Relay behaviour over real QUIC connections on localhost.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use teamsay_protocol::voice::{ClientVoice, ServerVoice};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_transport::quinn::Connection;
use teamsay_transport::{Fingerprint, ServerIdentity};

struct Server {
    addr: SocketAddr,
    pin: Fingerprint,
    relay: Arc<Relay>,
}

fn start(cfg: RelayConfig) -> Server {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = teamsay_transport::server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let relay = Relay::new(cfg);
    let server = Server {
        addr: ep.local_addr().unwrap(),
        pin: id.fingerprint(),
        relay: Arc::clone(&relay),
    };
    tokio::spawn(relay.serve(ep));
    server
}

async fn join(s: &Server) -> Connection {
    let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    teamsay_transport::connect(&ep, s.addr, "localhost", s.pin)
        .await
        .unwrap()
}

/// Waits until the relay has registered `n` peers, so no early datagram is lost.
async fn wait_peers(s: &Server, n: usize) {
    for _ in 0..200 {
        if s.relay.peer_count() == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("relay has {} peers, expected {n}", s.relay.peer_count());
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

#[tokio::test]
async fn fans_out_with_server_assigned_sender_and_skips_the_sender() {
    let s = start(RelayConfig::default());
    let (a, b, c) = (join(&s).await, join(&s).await, join(&s).await);
    wait_peers(&s, 3).await;

    for seq in 0..5 {
        a.send_datagram(voice(seq)).unwrap();
    }
    let mut from_a = None;
    for listener in [&b, &c] {
        for seq in 0..5 {
            let (sender, got_seq) = recv(listener).await.expect("listener gets every frame");
            assert_eq!(got_seq, seq);
            assert_ne!(sender, 0);
            assert_eq!(
                *from_a.get_or_insert(sender),
                sender,
                "one stable id per sender"
            );
        }
    }
    assert_eq!(recv(&a).await, None, "a sender never hears itself");

    b.send_datagram(voice(100)).unwrap();
    let (sender_b, _) = recv(&a).await.unwrap();
    assert_ne!(Some(sender_b), from_a, "different peers get different ids");
    assert_eq!(recv(&c).await.unwrap().0, sender_b);
}

#[tokio::test]
async fn forged_and_malformed_datagrams_are_dropped() {
    let s = start(RelayConfig::default());
    let (a, b) = (join(&s).await, join(&s).await);
    wait_peers(&s, 2).await;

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
    a.send_datagram(forged.into()).unwrap();
    a.send_datagram(Bytes::from_static(&[0x01, 0x09, 0, 0]))
        .unwrap(); // bad version
    a.send_datagram(Bytes::from_static(&[0x01])).unwrap(); // truncated
    a.send_datagram(voice(42)).unwrap();

    let (sender, seq) = recv(&b).await.expect("the valid frame arrives");
    assert_eq!(seq, 42, "nothing before the valid frame was relayed");
    assert_ne!(sender, 999);
    assert_eq!(recv(&b).await, None);
}

#[tokio::test]
async fn rate_limit_caps_frames_per_second() {
    let s = start(RelayConfig {
        max_packets_per_sec: 20,
        ..RelayConfig::default()
    });
    let (a, b) = (join(&s).await, join(&s).await);
    wait_peers(&s, 2).await;

    for seq in 0..200 {
        // Ignore local send-buffer drops; the cap is what is under test.
        let _ = a.send_datagram(voice(seq));
    }
    let mut got = 0;
    while recv(&b).await.is_some() {
        got += 1;
    }
    assert!((1..=20).contains(&got), "relayed {got} frames, cap is 20/s");
}

#[tokio::test]
async fn refuses_connections_beyond_capacity() {
    let s = start(RelayConfig {
        max_peers: 1,
        ..RelayConfig::default()
    });
    let _a = join(&s).await;
    wait_peers(&s, 1).await;

    let ep = teamsay_transport::client_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    assert!(
        teamsay_transport::connect(&ep, s.addr, "localhost", s.pin)
            .await
            .is_err()
    );
    assert_eq!(s.relay.peer_count(), 1);
}

#[tokio::test]
async fn disconnected_peer_is_removed() {
    let s = start(RelayConfig::default());
    let a = join(&s).await;
    let _b = join(&s).await;
    wait_peers(&s, 2).await;
    a.close(0u32.into(), b"bye");
    wait_peers(&s, 1).await;
}
