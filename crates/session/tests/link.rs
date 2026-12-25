//! The client session against a real server on localhost.

use std::sync::Arc;
use std::time::{Duration, Instant};

use teamsay_protocol::control::{ErrorCode, Request, StateEvent};
use teamsay_server::relay::{Relay, RelayConfig};
use teamsay_server::store::Store;
use teamsay_session::link::{Event, Link};
use teamsay_session::pipeline::Stats;
use teamsay_transport::auth::ClientKey;
use teamsay_transport::{ServerIdentity, Trust};

async fn next(link: &Link) -> Event {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(e) = link.events.try_recv() {
            return e;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no event within 2 s");
}

#[tokio::test]
async fn requests_events_refusals_and_ping() {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = teamsay_transport::server_endpoint("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let addr = ep.local_addr().unwrap().to_string();
    let cfg = RelayConfig {
        channels: vec!["Лобби".into(), "Рейд".into()],
        ..RelayConfig::default()
    };
    tokio::spawn(Relay::new(cfg, Store::open_in_memory().unwrap()).serve(ep));

    let link = Link::connect(
        &addr,
        Trust::Pinned(id.fingerprint()),
        "a",
        &ClientKey::ephemeral().unwrap(),
        Arc::new(Stats::default()),
        Arc::new(|| {}),
    )
    .await
    .unwrap();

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
            code: ErrorCode::UnknownChannel,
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
