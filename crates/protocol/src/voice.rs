//! Voice datagram format (PRD §9).
//!
//! All integers are big-endian.
//!
//! Client → server (`KIND_CLIENT_VOICE`), 12-byte header:
//! ```text
//! kind:u8 | version:u8 | stream_epoch:u16 | sequence:u32 | timestamp:u32 | payload
//! ```
//!
//! Server → client (`KIND_SERVER_VOICE`), 16-byte header: the server inserts the
//! authoritative `sender_id` taken from the authenticated session. A client cannot
//! name a sender: its packets have no such field.
//! ```text
//! kind:u8 | version:u8 | stream_epoch:u16 | sender_id:u32 | sequence:u32 | timestamp:u32 | payload
//! ```
//!
//! The payload is sealed by the sender for the others in the channel (ADR-0031); the server
//! does not look into it:
//! ```text
//! key_id:u32 | counter:u32 | encrypted opus frame | tag:16
//! ```

use crate::{MAX_DATAGRAM_SIZE, VOICE_VERSION};

pub const KIND_CLIENT_VOICE: u8 = 0x01;
pub const KIND_SERVER_VOICE: u8 = 0x02;

pub const CLIENT_HEADER_LEN: usize = 12;
pub const SERVER_HEADER_LEN: usize = 16;

/// Largest payload that still fits a relayed packet within `MAX_DATAGRAM_SIZE`.
/// Clients must respect it so the server never has to drop a packet for growing
/// past the limit when it adds `sender_id`.
pub const MAX_PAYLOAD: usize = MAX_DATAGRAM_SIZE - SERVER_HEADER_LEN;

/// What sealing adds to an Opus frame: key id, counter and tag.
pub const SEAL_OVERHEAD: usize = 4 + 4 + 16;

/// Largest Opus frame that fits once sealed.
pub const MAX_OPUS_PAYLOAD: usize = MAX_PAYLOAD - SEAL_OVERHEAD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    TooLong,
    UnknownKind(u8),
    UnsupportedVersion(u8),
    EmptyPayload,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => f.write_str("voice datagram shorter than its header"),
            Self::TooLong => f.write_str("voice datagram exceeds the size limit"),
            Self::UnknownKind(k) => write!(f, "unknown voice datagram kind 0x{k:02x}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported voice datagram version {v}"),
            Self::EmptyPayload => f.write_str("voice datagram has no payload"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Voice frame sent by a client. Borrows its payload from the received buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientVoice<'a> {
    pub stream_epoch: u16,
    pub sequence: u32,
    pub timestamp: u32,
    pub payload: &'a [u8],
}

/// Voice frame relayed by the server with the authoritative sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerVoice<'a> {
    pub stream_epoch: u16,
    pub sender_id: u32,
    pub sequence: u32,
    pub timestamp: u32,
    pub payload: &'a [u8],
}

fn check_common(buf: &[u8], kind: u8, header_len: usize) -> Result<(), DecodeError> {
    // Length is checked before anything is read or allocated (PRD §9).
    if buf.len() > MAX_DATAGRAM_SIZE {
        return Err(DecodeError::TooLong);
    }
    // Kind and version come first so a wrong-kind packet is reported as such,
    // whatever its length.
    match buf {
        [] => return Err(DecodeError::TooShort),
        [k, ..] if *k != kind => return Err(DecodeError::UnknownKind(*k)),
        [_, v, ..] if *v != VOICE_VERSION => return Err(DecodeError::UnsupportedVersion(*v)),
        _ => {}
    }
    if buf.len() < header_len {
        return Err(DecodeError::TooShort);
    }
    if buf.len() == header_len {
        return Err(DecodeError::EmptyPayload);
    }
    Ok(())
}

fn u16_at(buf: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([buf[at], buf[at + 1]])
}

fn u32_at(buf: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

impl<'a> ClientVoice<'a> {
    pub fn decode(buf: &'a [u8]) -> Result<Self, DecodeError> {
        check_common(buf, KIND_CLIENT_VOICE, CLIENT_HEADER_LEN)?;
        let payload = &buf[CLIENT_HEADER_LEN..];
        if payload.len() > MAX_PAYLOAD {
            return Err(DecodeError::TooLong);
        }
        Ok(Self {
            stream_epoch: u16_at(buf, 2),
            sequence: u32_at(buf, 4),
            timestamp: u32_at(buf, 8),
            payload,
        })
    }

    /// Writes the datagram into `out`, replacing its contents. Reusing `out`
    /// avoids an allocation per frame.
    ///
    /// # Panics
    /// If the payload is empty or longer than [`MAX_PAYLOAD`]; the encoder
    /// is configured so that this cannot happen.
    pub fn encode(&self, out: &mut Vec<u8>) {
        assert!(
            !self.payload.is_empty() && self.payload.len() <= MAX_PAYLOAD,
            "payload of {} bytes is outside 1..={MAX_PAYLOAD}",
            self.payload.len()
        );
        out.clear();
        out.push(KIND_CLIENT_VOICE);
        out.push(VOICE_VERSION);
        out.extend_from_slice(&self.stream_epoch.to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.timestamp.to_be_bytes());
        out.extend_from_slice(self.payload);
    }

    /// Builds the packet the server forwards, stamping the sender the server
    /// authenticated, never one the client supplied.
    pub fn relay(&self, sender_id: u32) -> ServerVoice<'a> {
        ServerVoice {
            stream_epoch: self.stream_epoch,
            sender_id,
            sequence: self.sequence,
            timestamp: self.timestamp,
            payload: self.payload,
        }
    }
}

impl<'a> ServerVoice<'a> {
    pub fn decode(buf: &'a [u8]) -> Result<Self, DecodeError> {
        check_common(buf, KIND_SERVER_VOICE, SERVER_HEADER_LEN)?;
        Ok(Self {
            stream_epoch: u16_at(buf, 2),
            sender_id: u32_at(buf, 4),
            sequence: u32_at(buf, 8),
            timestamp: u32_at(buf, 12),
            payload: &buf[SERVER_HEADER_LEN..],
        })
    }

    /// Writes the datagram into `out`, replacing its contents.
    pub fn encode(&self, out: &mut Vec<u8>) {
        assert!(
            !self.payload.is_empty() && self.payload.len() <= MAX_PAYLOAD,
            "payload of {} bytes is outside 1..={MAX_PAYLOAD}",
            self.payload.len()
        );
        out.clear();
        out.push(KIND_SERVER_VOICE);
        out.push(VOICE_VERSION);
        out.extend_from_slice(&self.stream_epoch.to_be_bytes());
        out.extend_from_slice(&self.sender_id.to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.timestamp.to_be_bytes());
        out.extend_from_slice(self.payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ClientVoice<'static> {
        ClientVoice {
            stream_epoch: 0xBEEF,
            sequence: u32::MAX,
            timestamp: 0x0102_0304,
            payload: &[0xAA, 0xBB, 0xCC],
        }
    }

    #[test]
    fn client_round_trip() {
        let mut buf = Vec::new();
        sample().encode(&mut buf);
        assert_eq!(buf.len(), CLIENT_HEADER_LEN + 3);
        assert_eq!(ClientVoice::decode(&buf), Ok(sample()));
    }

    #[test]
    fn relay_round_trip_uses_server_sender() {
        let mut buf = Vec::new();
        sample().relay(42).encode(&mut buf);
        let got = ServerVoice::decode(&buf).unwrap();
        assert_eq!(got.sender_id, 42);
        assert_eq!(got.sequence, u32::MAX);
        assert_eq!(got.timestamp, 0x0102_0304);
        assert_eq!(got.stream_epoch, 0xBEEF);
        assert_eq!(got.payload, &[0xAA, 0xBB, 0xCC]);
    }

    #[test]
    fn client_packet_is_not_accepted_as_server_packet() {
        // A client cannot pass off its own datagram as a relayed one with a forged sender.
        let mut buf = Vec::new();
        sample().encode(&mut buf);
        assert_eq!(
            ServerVoice::decode(&buf),
            Err(DecodeError::UnknownKind(KIND_CLIENT_VOICE))
        );
    }

    #[test]
    fn rejects_malformed() {
        assert_eq!(ClientVoice::decode(&[]), Err(DecodeError::TooShort));
        assert_eq!(
            ClientVoice::decode(&[KIND_CLIENT_VOICE, VOICE_VERSION, 0, 0]),
            Err(DecodeError::TooShort)
        );

        let mut buf = Vec::new();
        sample().encode(&mut buf);

        let mut bad = buf.clone();
        bad[0] = 0x7F;
        assert_eq!(
            ClientVoice::decode(&bad),
            Err(DecodeError::UnknownKind(0x7F))
        );

        let mut bad = buf.clone();
        bad[1] = 9;
        assert_eq!(
            ClientVoice::decode(&bad),
            Err(DecodeError::UnsupportedVersion(9))
        );

        assert_eq!(
            ClientVoice::decode(&buf[..CLIENT_HEADER_LEN]),
            Err(DecodeError::EmptyPayload)
        );
    }

    #[test]
    fn enforces_size_limits() {
        let max = vec![1u8; MAX_PAYLOAD];
        let mut buf = Vec::new();
        let v = ClientVoice {
            payload: &max,
            ..sample()
        };
        v.encode(&mut buf);
        assert!(ClientVoice::decode(&buf).is_ok());

        // The relayed form of the largest allowed payload still fits the limit.
        let mut relayed = Vec::new();
        v.relay(1).encode(&mut relayed);
        assert_eq!(relayed.len(), MAX_DATAGRAM_SIZE);
        assert!(ServerVoice::decode(&relayed).is_ok());

        // One byte more is rejected even though the datagram itself is under 1200.
        buf.push(0);
        assert_eq!(ClientVoice::decode(&buf), Err(DecodeError::TooLong));

        assert_eq!(
            ClientVoice::decode(&vec![KIND_CLIENT_VOICE; MAX_DATAGRAM_SIZE + 1]),
            Err(DecodeError::TooLong)
        );
    }

    #[test]
    #[should_panic]
    fn encode_rejects_oversized_payload() {
        let big = vec![0u8; MAX_PAYLOAD + 1];
        ClientVoice {
            payload: &big,
            ..sample()
        }
        .encode(&mut Vec::new());
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        // Cheap deterministic sweep until the fuzz target lands (PRD §7, §15).
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut buf = vec![0u8; MAX_DATAGRAM_SIZE + 8];
        for _ in 0..20_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let len = (state % buf.len() as u64) as usize;
            for b in buf.iter_mut().take(len) {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *b = state as u8;
            }
            // Bias the first bytes toward valid kinds/versions to reach deeper branches.
            if len >= 2 {
                buf[0] = 1 + (state % 2) as u8;
                buf[1] = VOICE_VERSION;
            }
            let _ = ClientVoice::decode(&buf[..len]);
            let _ = ServerVoice::decode(&buf[..len]);
        }
    }
}
