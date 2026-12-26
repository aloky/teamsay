//! QUIC endpoint construction for client and server.

use std::net::SocketAddr;
use std::sync::Arc;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig, TransportConfig, VarInt};
use rustls::crypto::CryptoProvider;

use crate::verify::{Trust, TrustVerifier};
use crate::{
    Fingerprint, HANDSHAKE_TIMEOUT, IDLE_TIMEOUT, KEEP_ALIVE_INTERVAL, ServerIdentity,
    TransportError,
};

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn transport_config() -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    t.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    t.max_idle_timeout(Some(
        IDLE_TIMEOUT
            .try_into()
            .expect("idle timeout fits a QUIC varint"),
    ));
    // Bounded datagram queues (PRD §8): ~100 frames of the largest allowed size.
    let buf = 100 * teamsay_protocol::MAX_DATAGRAM_SIZE;
    t.datagram_receive_buffer_size(Some(buf));
    t.datagram_send_buffer_size(buf);
    // Control traffic uses a few bidirectional streams; no unidirectional ones yet.
    t.max_concurrent_bidi_streams(VarInt::from_u32(4));
    t.max_concurrent_uni_streams(VarInt::from_u32(0));
    Arc::new(t)
}

/// Server endpoint bound to `bind`, presenting `identity`, accepting ALPN `teamsay/1` only.
pub fn server_endpoint(
    bind: SocketAddr,
    identity: &ServerIdentity,
) -> Result<Endpoint, TransportError> {
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(identity.cert_chain(), identity.private_key())?;
    tls.alpn_protocols = vec![teamsay_protocol::ALPN.to_vec()];
    // 0-RTT data could be replayed; nothing in TeamSay needs it.
    tls.max_early_data_size = 0;

    let quic = QuicServerConfig::try_from(tls)
        .map_err(|e| TransportError::InvalidIdentity(e.to_string()))?;
    let mut config = ServerConfig::with_crypto(Arc::new(quic));
    config.transport_config(transport_config());
    Ok(Endpoint::server(config, bind)?)
}

/// Client endpoint on an ephemeral local port.
pub fn client_endpoint(bind: SocketAddr) -> Result<Endpoint, TransportError> {
    Ok(Endpoint::client(bind)?)
}

/// Connects to `addr`, trusting only the certificate with fingerprint `pin`.
///
/// `server_name` is sent as SNI; with a pinned certificate it is not used for trust.
pub async fn connect(
    endpoint: &Endpoint,
    addr: SocketAddr,
    server_name: &str,
    pin: Fingerprint,
) -> Result<Connection, TransportError> {
    connect_trusting(endpoint, addr, server_name, Trust::Pinned(pin))
        .await
        .map(|(conn, _)| conn)
}

/// Connects to `addr` with the given [`Trust`]; returns the connection and the
/// fingerprint of the certificate the server presented. A pinned fingerprint that
/// does not match gives [`TransportError::CertificateChanged`].
pub async fn connect_trusting(
    endpoint: &Endpoint,
    addr: SocketAddr,
    server_name: &str,
    trust: Trust,
) -> Result<(Connection, Fingerprint), TransportError> {
    let provider = provider();
    let verifier = Arc::new(TrustVerifier::new(trust, provider.clone()));
    let presented = Arc::clone(&verifier.presented);
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous() // custom verifier API; verification itself stays on (see verify.rs)
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![teamsay_protocol::ALPN.to_vec()];

    let quic = QuicClientConfig::try_from(tls)
        .map_err(|e| TransportError::InvalidIdentity(e.to_string()))?;
    let mut config = ClientConfig::new(Arc::new(quic));
    config.transport_config(transport_config());

    let connecting = endpoint.connect_with(config, addr, server_name)?;
    let result = tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting)
        .await
        .map_err(|_| TransportError::HandshakeTimeout)?;
    let seen = presented.lock().ok().and_then(|p| *p);
    match (result, seen) {
        (Ok(conn), Some(fp)) => Ok((require_datagrams(conn)?, fp)),
        (Ok(conn), None) => {
            conn.close(VarInt::from_u32(0), b"no certificate");
            Err(TransportError::InvalidIdentity(
                "server presented no certificate".into(),
            ))
        }
        (Err(e), seen) => Err(match (trust, seen) {
            (Trust::Pinned(expected), Some(presented)) if presented != expected => {
                TransportError::CertificateChanged {
                    expected,
                    presented,
                }
            }
            _ => e.into(),
        }),
    }
}

/// Completes an incoming connection on the server, bounded by [`HANDSHAKE_TIMEOUT`].
pub async fn accept(incoming: quinn::Incoming) -> Result<Connection, TransportError> {
    let conn = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming)
        .await
        .map_err(|_| TransportError::HandshakeTimeout)??;
    require_datagrams(conn)
}

/// What the client called the server in the TLS handshake (SNI). Anybody on the way can read it.
pub fn asked_name(conn: &Connection) -> Option<String> {
    let data = conn.handshake_data()?;
    let data = data
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .ok()?;
    data.server_name
}

/// Rejects a connection that cannot carry a full-size voice datagram.
fn require_datagrams(conn: Connection) -> Result<Connection, TransportError> {
    let fits = conn
        .max_datagram_size()
        .is_some_and(|max| max >= teamsay_protocol::MAX_DATAGRAM_SIZE);
    if !fits {
        conn.close(VarInt::from_u32(0), b"datagrams unsupported");
        return Err(TransportError::DatagramsUnsupported);
    }
    Ok(conn)
}
