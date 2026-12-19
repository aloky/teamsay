use std::net::SocketAddr;

use bytes::Bytes;
use teamsay_transport::{
    Fingerprint, ServerIdentity, TransportError, accept, client_endpoint, connect, server_endpoint,
};

fn localhost() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn start_server() -> (quinn::Endpoint, Fingerprint) {
    let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
    let ep = server_endpoint(localhost(), &id).unwrap();
    (ep, id.fingerprint())
}

use teamsay_transport::quinn;

#[tokio::test]
async fn datagrams_flow_both_ways_with_pinned_certificate() {
    let (server, pin) = start_server();
    let addr = server.local_addr().unwrap();

    let srv = tokio::spawn(async move {
        let conn = accept(server.accept().await.unwrap()).await.unwrap();
        let full = conn.read_datagram().await.unwrap();
        assert_eq!(full.len(), teamsay_protocol::MAX_DATAGRAM_SIZE);
        let got = conn.read_datagram().await.unwrap();
        conn.send_datagram(Bytes::from([b"echo:".as_slice(), &got].concat()))
            .unwrap();
        // Keep the connection open until the client has read the reply.
        conn.closed().await;
    });

    let client = client_endpoint(localhost()).unwrap();
    let conn = connect(&client, addr, "localhost", pin).await.unwrap();
    // A full-size voice datagram fits from the very first packet, before MTU discovery.
    let full = Bytes::from(vec![0u8; teamsay_protocol::MAX_DATAGRAM_SIZE]);
    conn.send_datagram(full).unwrap();
    assert_eq!(
        conn.handshake_data()
            .unwrap()
            .downcast::<quinn::crypto::rustls::HandshakeData>()
            .unwrap()
            .protocol
            .unwrap(),
        teamsay_protocol::ALPN
    );

    conn.send_datagram(Bytes::from_static(b"hi")).unwrap();
    assert_eq!(&conn.read_datagram().await.unwrap()[..], b"echo:hi");
    conn.close(0u32.into(), b"done");
    srv.await.unwrap();
}

#[tokio::test]
async fn wrong_fingerprint_is_rejected() {
    let (server, real) = start_server();
    let addr = server.local_addr().unwrap();
    tokio::spawn(async move {
        if let Some(inc) = server.accept().await {
            let _ = accept(inc).await;
        }
    });

    let other = ServerIdentity::generate(vec!["localhost".into()])
        .unwrap()
        .fingerprint();
    let client = client_endpoint(localhost()).unwrap();
    let err = connect(&client, addr, "localhost", other)
        .await
        .unwrap_err();
    // The caller learns both values, to warn the user (PRD §10).
    match err {
        TransportError::CertificateChanged {
            expected,
            presented,
        } => {
            assert_eq!(expected, other);
            assert_eq!(presented, real);
        }
        other => panic!("expected CertificateChanged, got {other:?}"),
    }
}

#[tokio::test]
async fn first_use_reports_the_servers_fingerprint() {
    use teamsay_transport::{Trust, connect_trusting};

    let (server, real) = start_server();
    let addr = server.local_addr().unwrap();
    tokio::spawn(async move {
        while let Some(inc) = server.accept().await {
            if let Ok(c) = accept(inc).await {
                tokio::spawn(async move { c.closed().await });
            }
        }
    });
    let client = client_endpoint(localhost()).unwrap();
    let (_c, fp) = connect_trusting(&client, addr, "localhost", Trust::FirstUse)
        .await
        .unwrap();
    assert_eq!(fp, real);
    // Remembered, it pins: the same server is accepted again.
    let (_c2, again) = connect_trusting(&client, addr, "localhost", Trust::Pinned(fp))
        .await
        .unwrap();
    assert_eq!(again, real);
}

/// The authentication binding (ADR-0009) relies on both ends deriving the same
/// exporter value, and on every connection deriving a different one.
#[tokio::test]
async fn tls_exporter_matches_per_connection() {
    use teamsay_transport::auth::exporter;

    let (server, pin) = start_server();
    let addr = server.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let mut values = Vec::new();
        for _ in 0..2 {
            let conn = accept(server.accept().await.unwrap()).await.unwrap();
            values.push(exporter(&conn).unwrap());
            // Keep it open until the client has read its own value.
            let c = conn.clone();
            tokio::spawn(async move { c.closed().await });
        }
        values
    });
    let client = client_endpoint(localhost()).unwrap();
    let mut mine = Vec::new();
    let mut conns = Vec::new();
    for _ in 0..2 {
        let conn = connect(&client, addr, "localhost", pin).await.unwrap();
        mine.push(exporter(&conn).unwrap());
        conns.push(conn);
    }
    let theirs = srv.await.unwrap();
    assert_eq!(mine, theirs);
    assert_ne!(mine[0], mine[1]);
}
