//! TeamSay transport (PRD §7.1, §10).
//!
//! - QUIC (Quinn) on one UDP port; voice as DATAGRAM frames, control on streams.
//! - TLS 1.3 only, ALPN `teamsay/1`.
//! - The server presents a self-signed certificate created on first start. The client
//!   remembers its SHA-256 fingerprint on the first connection and from then on accepts
//!   only that certificate (trust on first use, ADR-0010); a fingerprint can also be
//!   pinned up front. The handshake signature is always checked against the presented
//!   certificate.
//! - Clients prove an Ed25519 identity by signing a server challenge bound to the TLS
//!   session ([`auth`], ADR-0009).

pub mod auth;
pub mod control;
mod endpoint;
pub mod identity;
pub mod seal;
mod verify;

pub use endpoint::{
    accept, asked_name, client_endpoint, connect, connect_trusting, server_endpoint,
};
pub use identity::{Fingerprint, ServerIdentity};
pub use quinn;
pub use verify::Trust;

use std::time::Duration;

/// Default server UDP port (PRD §14).
pub const DEFAULT_PORT: u16 = 7443;

/// Upper bound on the QUIC + TLS handshake (PRD §10).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Keep-alive keeps NAT bindings open and detects dead peers.
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_millis(1500);

/// Idle timeout after which a silent peer is dropped. Short enough to start the
/// reconnect within the PRD's 10 s recovery target (§13), long enough to miss two
/// keep-alives (ADR-0012).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5);

/// Application close code: the same user connected again, this session is over.
/// The client must not reconnect, or two clients would replace each other forever.
pub const CLOSE_REPLACED: u32 = 2;

/// Application close codes: removed by a moderator, the close reason is theirs (UTF-8,
/// may be empty). The client must not reconnect by itself.
pub const CLOSE_KICKED: u32 = 3;
pub const CLOSE_BANNED: u32 = 4;

/// Application close code: there is no such lobby, or no longer (ADR-0030).
pub const CLOSE_NO_LOBBY: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("tls configuration error: {0}")]
    Tls(#[from] rustls::Error),
    #[error("certificate generation failed: {0}")]
    CertGen(#[from] rcgen::Error),
    #[error("invalid server identity: {0}")]
    InvalidIdentity(String),
    #[error("invalid certificate fingerprint")]
    InvalidFingerprint,
    #[error("cannot start connection: {0}")]
    Connect(#[from] quinn::ConnectError),
    #[error("connection failed: {0}")]
    Connection(#[from] quinn::ConnectionError),
    #[error("handshake timed out")]
    HandshakeTimeout,
    #[error("connection cannot carry voice datagrams (unsupported or too small)")]
    DatagramsUnsupported,
    #[error("control stream read failed: {0}")]
    ControlRead(#[from] quinn::ReadExactError),
    #[error("control stream write failed: {0}")]
    ControlWrite(#[from] quinn::WriteError),
    #[error("server refused: {0:?}")]
    Refused(teamsay_protocol::control::RefuseReason),
    #[error("unexpected control message")]
    UnexpectedMessage,
    #[error("invalid control message: {0}")]
    Control(#[from] teamsay_protocol::control::ControlError),
    #[error("identity key: {0}")]
    Key(String),
    /// The server presented another certificate than the remembered one: a new
    /// server certificate, or someone in between (PRD §10).
    #[error("server certificate changed: expected {expected}, presented {presented}")]
    CertificateChanged {
        expected: Fingerprint,
        presented: Fingerprint,
    },
}
