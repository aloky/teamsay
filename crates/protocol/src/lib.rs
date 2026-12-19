//! Team Say wire protocol (PRD §9).
//!
//! P0 scope: the voice datagram format and sequence/timestamp arithmetic.
//! Control messages (Hello, Authenticate, ...) arrive in P1.

pub mod seq;
pub mod voice;

/// ALPN identifier negotiated on the QUIC connection.
pub const ALPN: &[u8] = b"teamsay/1";

/// Voice datagram format version.
pub const VOICE_VERSION: u8 = 1;

/// Initial upper bound for a voice datagram, before QUIC negotiates its own limit (PRD §9).
pub const MAX_DATAGRAM_SIZE: usize = 1200;

/// Upper bound for a reliable control frame (PRD §9).
pub const MAX_CONTROL_FRAME_SIZE: usize = 64 * 1024;

/// Audio clock: 48 kHz, mono, 20 ms frames (PRD §8).
pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: u32 = 960;
