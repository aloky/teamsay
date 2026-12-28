//! TeamSay wire protocol (PRD §9).
//!
//! - [`voice`]: voice datagrams (ADR-0001) and wrapping sequence arithmetic ([`seq`]).
//! - [`control`]: authentication, nickname, channels, users and chat on the reliable
//!   stream (ADR-0005, ADR-0009).

pub mod channel;
pub mod control;
pub mod moderation;
pub mod seq;
pub mod voice;

/// ALPN identifier negotiated on the QUIC connection.
pub const ALPN: &[u8] = b"teamsay/1";

/// Voice datagram format version. 2: sealed payload.
pub const VOICE_VERSION: u8 = 2;

/// Upper bound for a voice datagram payload (ADR-0001).
///
/// QUIC guarantees 1200-byte packets on every path (the PRD's initial bound). After
/// QUIC headers, AEAD tag and DATAGRAM frame header, Quinn offers 1162 bytes of
/// datagram payload at that MTU; 1100 keeps a margin for longer connection IDs.
pub const MAX_DATAGRAM_SIZE: usize = 1100;

/// Upper bound for a reliable control frame (PRD §9).
pub const MAX_CONTROL_FRAME_SIZE: usize = 192 * 1024;

/// Audio clock: 48 kHz, mono, 20 ms frames (PRD §8).
pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: u32 = 960;
