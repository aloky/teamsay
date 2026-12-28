//! A conversation goes on while others come and go: every time all keys change.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use teamsay_protocol::channel::Password;
use teamsay_protocol::control::Request;
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_session::link::{Link, Who};
use teamsay_session::pipeline::{Outgoing, Stats};
use teamsay_transport::auth::ClientKey;
use teamsay_transport::{ServerIdentity, Trust, server_endpoint};
use tokio::net::UdpSocket;

/// Every packet takes 40 to 60 ms each way, out of order.
async fn slow_network(server: SocketAddr) -> SocketAddr {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = front.local_addr().unwrap();
    tokio::spawn(async move {
        let mut backs: HashMap<SocketAddr, Arc<UdpSocket>> = HashMap::new();
        let mut buf = vec![0; 2048];
        let mut n = 0u64;
        loop {
            let Ok((len, client)) = front.recv_from(&mut buf).await else {
                continue;
            };
            if let Entry::Vacant(new) = backs.entry(client) {
                let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                new.insert(Arc::clone(&back));
                let front = Arc::clone(&front);
                tokio::spawn(async move {
                    let mut buf = vec![0; 2048];
                    let mut n = 0u64;
                    loop {
                        let Ok((len, _)) = back.recv_from(&mut buf).await else {
                            continue;
                        };
                        n += 1;
                        later(n, buf[..len].to_vec(), Arc::clone(&front), client);
                    }
                });
            }
            n += 1;
            let packet = buf[..len].to_vec();
            later(n, packet, Arc::clone(&backs[&client]), server);
        }
    });
    addr
}

fn later(n: u64, packet: Vec<u8>, by: Arc<UdpSocket>, to: SocketAddr) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40 + n * 7 % 21)).await;
        let _ = by.send_to(&packet, to).await;
    });
}

async fn join(addr: SocketAddr, id: &ServerIdentity, nickname: String) -> Link {
    let who = Who {
        nickname,
        key: Arc::new(ClientKey::ephemeral().unwrap()),
        password: Password::default(),
    };
    let (trust, stats) = (Trust::Pinned(id.fingerprint()), Arc::new(Stats::default()));
    let (address, wake) = (addr.to_string(), Arc::new(|| {}));
    Link::connect(&address, trust, who, stats, || None, wake)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nobody_is_interrupted_when_others_come_and_go() {
    const FRAMES: u32 = 400;
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = slow_network(ep.local_addr().unwrap()).await;
    let cfg = RelayConfig {
        channels: vec!["1".into(), "2".into()],
        ..RelayConfig::default()
    };
    let relay = Relay::new(cfg, Store::open_in_memory().unwrap()).unwrap();
    tokio::spawn(relay.serve(ep));
    let a = join(addr, &id, "a".into()).await;
    let mut b = join(addr, &id, "b".into()).await;
    // Read as the sound does, or the queue would be full.
    let incoming = b.incoming.take().unwrap();
    let ear = std::thread::spawn(move || incoming.iter().collect::<Vec<_>>());
    tokio::time::sleep(Duration::from_secs(1)).await;

    let others = async {
        for n in 0..6 {
            let c = join(addr, &id, format!("c{n}")).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            if n % 2 == 0 {
                c.send(Request::Join { channel: 2 });
                tokio::time::sleep(Duration::from_millis(300)).await;
                c.send(Request::Join { channel: 1 });
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            c.disconnect();
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let talk = async {
        let mut every = tokio::time::interval(Duration::from_millis(20));
        for sequence in 0..FRAMES {
            every.tick().await;
            let frame = Outgoing {
                epoch: 1,
                sequence,
                timestamp: sequence * 960,
                payload: vec![7; 60 + sequence as usize % 60].into(),
            };
            a.outgoing.send(frame).await.unwrap();
        }
    };
    tokio::join!(others, talk);
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.disconnect();
    let mut heard = ear.join().unwrap();
    heard.sort_by_key(|v| v.sequence);
    let missing: Vec<_> = (0..FRAMES)
        .filter(|s| heard.binary_search_by_key(s, |v| v.sequence).is_err())
        .collect();
    println!("{} of {FRAMES} heard, missing {missing:?}", heard.len());
    assert!(missing.len() <= 4, "missing {missing:?}");
}
