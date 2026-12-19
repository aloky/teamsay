//! Control messages on the reliable QUIC stream (ADR-0005).
//!
//! After the QUIC handshake the client opens one bidirectional stream:
//!
//! ```text
//! client: Hello { version, nickname, public_key }
//! server: Challenge { nonce }                       (or Refused, then close)
//! client: Authenticate { signature }                over auth_message(...)
//! server: Welcome { ..., user_id }                  (or Refused, then close)
//! ```
//!
//! The signature proves the client holds the Ed25519 key behind `public_key`; the
//! server maps that key to a persistent user id (ADR-0009). The signed message binds
//! the server's nonce and the TLS session (keying-material exporter), so a signature
//! cannot be replayed or relayed to another connection. After `Welcome` the server
//! keeps the client's view of channels and users current with events. Voice
//! datagrams are relayed only between users in the same channel and only after
//! `Welcome`.
//!
//! Frame: `len: u32 BE` (body length, at most [`MAX_CONTROL_FRAME_SIZE`]), then the
//! body: `tag: u8` and the fields in order. Integers are big-endian, `bool` is one
//! byte 0/1, strings are `len: u16 BE` + UTF-8, lists are `count: u16 BE` + items.
//! Trailing bytes in a body are an error.

use crate::MAX_CONTROL_FRAME_SIZE;

/// Control protocol version, sent in `Hello` and `Welcome`. 2: authentication.
pub const CONTROL_VERSION: u16 = 2;
/// Length prefix of a control frame.
pub const FRAME_HEADER_LEN: usize = 4;

pub const MAX_NICKNAME_CHARS: usize = 32;
pub const MAX_CHANNEL_NAME_CHARS: usize = 40;
pub const MAX_SERVER_NAME_CHARS: usize = 64;
pub const MAX_CHAT_CHARS: usize = 1000;

/// Ed25519 public key.
pub type PublicKey = [u8; 32];
/// Ed25519 signature.
pub type Signature = [u8; 64];
/// Server challenge.
pub type Nonce = [u8; 32];

/// TLS keying-material exporter label (RFC 5705/8446) for the authentication binding.
pub const AUTH_EXPORTER_LABEL: &[u8] = b"EXPORTER-teamsay-client-auth";
/// Exporter output length.
pub const AUTH_EXPORTER_LEN: usize = 32;
/// Domain separation: these signatures are valid for nothing else.
const AUTH_DOMAIN: &[u8] = b"teamsay/1 client-auth\0";

/// The message a client signs: domain, TLS exporter of this connection, the
/// server's nonce and the client's own public key.
pub fn auth_message(
    exporter: &[u8; AUTH_EXPORTER_LEN],
    nonce: &Nonce,
    public_key: &PublicKey,
) -> Vec<u8> {
    let mut m = Vec::with_capacity(AUTH_DOMAIN.len() + AUTH_EXPORTER_LEN + 64);
    m.extend_from_slice(AUTH_DOMAIN);
    m.extend_from_slice(exporter);
    m.extend_from_slice(nonce);
    m.extend_from_slice(public_key);
    m
}

/// The version field of a `Hello` body, read before the rest so that clients of
/// another version get [`RefuseReason::VersionMismatch`], whatever else their
/// `Hello` contains.
pub fn hello_version(body: &[u8]) -> Option<u16> {
    match body {
        [tag::HELLO, a, b, ..] => Some(u16::from_be_bytes([*a, *b])),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Also the `sender_id` of this user's voice datagrams.
    pub id: u32,
    pub nickname: String,
    pub channel: u32,
    pub muted: bool,
    pub deafened: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTarget {
    /// Everyone on the server.
    Server,
    /// The sender's current channel.
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefuseReason {
    VersionMismatch,
    NicknameInvalid,
    NicknameTaken,
    ServerFull,
    /// Malformed or unexpected message.
    Protocol,
    /// Did not complete the handshake in time.
    Timeout,
    /// Signature missing or invalid.
    AuthFailed,
    /// The server failed internally (e.g. its database); try again later.
    ServerError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMsg {
    Hello {
        version: u16,
        nickname: String,
        public_key: PublicKey,
    },
    Authenticate {
        signature: Signature,
    },
    Join {
        channel: u32,
    },
    SetState {
        muted: bool,
        deafened: bool,
    },
    Chat {
        target: ChatTarget,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMsg {
    Welcome {
        version: u16,
        /// The receiving user's id.
        user_id: u32,
        server_name: String,
        channels: Vec<Channel>,
        /// Everyone online, the receiving user included.
        users: Vec<User>,
    },
    Refused {
        reason: RefuseReason,
    },
    Challenge {
        nonce: Nonce,
    },
    UserJoined(User),
    UserLeft {
        user: u32,
    },
    UserMoved {
        user: u32,
        channel: u32,
    },
    UserState {
        user: u32,
        muted: bool,
        deafened: bool,
    },
    Chat {
        from: u32,
        target: ChatTarget,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    #[error("control message truncated")]
    Truncated,
    #[error("trailing bytes after control message")]
    Trailing,
    #[error("unknown control message tag {0:#04x}")]
    UnknownTag(u8),
    #[error("invalid value in control message")]
    InvalidValue,
    #[error("control frame of {0} bytes exceeds the limit")]
    TooLarge(usize),
}

mod tag {
    pub const HELLO: u8 = 0x01;
    pub const JOIN: u8 = 0x02;
    pub const SET_STATE: u8 = 0x03;
    pub const CHAT: u8 = 0x04;
    pub const AUTHENTICATE: u8 = 0x05;

    pub const WELCOME: u8 = 0x81;
    pub const REFUSED: u8 = 0x82;
    pub const USER_JOINED: u8 = 0x83;
    pub const USER_LEFT: u8 = 0x84;
    pub const USER_MOVED: u8 = 0x85;
    pub const USER_STATE: u8 = 0x86;
    pub const S_CHAT: u8 = 0x87;
    pub const CHALLENGE: u8 = 0x88;
}

impl ClientMsg {
    /// Appends one frame (length prefix included) to `out`.
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w| match self {
            Self::Hello {
                version,
                nickname,
                public_key,
            } => {
                w.u8(tag::HELLO);
                w.u16(*version);
                w.str(nickname);
                w.bytes(public_key);
            }
            Self::Authenticate { signature } => {
                w.u8(tag::AUTHENTICATE);
                w.bytes(signature);
            }
            Self::Join { channel } => {
                w.u8(tag::JOIN);
                w.u32(*channel);
            }
            Self::SetState { muted, deafened } => {
                w.u8(tag::SET_STATE);
                w.bool(*muted);
                w.bool(*deafened);
            }
            Self::Chat { target, text } => {
                w.u8(tag::CHAT);
                w.target(*target);
                w.str(text);
            }
        });
    }

    /// Decodes a frame body (without the length prefix).
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        let msg = match r.u8()? {
            tag::HELLO => Self::Hello {
                version: r.u16()?,
                nickname: r.str()?,
                public_key: r.array()?,
            },
            tag::AUTHENTICATE => Self::Authenticate {
                signature: r.array()?,
            },
            tag::JOIN => Self::Join { channel: r.u32()? },
            tag::SET_STATE => Self::SetState {
                muted: r.bool()?,
                deafened: r.bool()?,
            },
            tag::CHAT => Self::Chat {
                target: r.target()?,
                text: r.str()?,
            },
            t => return Err(ControlError::UnknownTag(t)),
        };
        r.finish()?;
        Ok(msg)
    }
}

impl ServerMsg {
    /// Appends one frame (length prefix included) to `out`.
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w| match self {
            Self::Welcome {
                version,
                user_id,
                server_name,
                channels,
                users,
            } => {
                w.u8(tag::WELCOME);
                w.u16(*version);
                w.u32(*user_id);
                w.str(server_name);
                w.u16(len_u16(channels.len()));
                for c in channels {
                    w.u32(c.id);
                    w.str(&c.name);
                }
                w.u16(len_u16(users.len()));
                for u in users {
                    w.user(u);
                }
            }
            Self::Refused { reason } => {
                w.u8(tag::REFUSED);
                w.u8(match reason {
                    RefuseReason::VersionMismatch => 1,
                    RefuseReason::NicknameInvalid => 2,
                    RefuseReason::NicknameTaken => 3,
                    RefuseReason::ServerFull => 4,
                    RefuseReason::Protocol => 5,
                    RefuseReason::Timeout => 6,
                    RefuseReason::AuthFailed => 7,
                    RefuseReason::ServerError => 8,
                });
            }
            Self::Challenge { nonce } => {
                w.u8(tag::CHALLENGE);
                w.bytes(nonce);
            }
            Self::UserJoined(u) => {
                w.u8(tag::USER_JOINED);
                w.user(u);
            }
            Self::UserLeft { user } => {
                w.u8(tag::USER_LEFT);
                w.u32(*user);
            }
            Self::UserMoved { user, channel } => {
                w.u8(tag::USER_MOVED);
                w.u32(*user);
                w.u32(*channel);
            }
            Self::UserState {
                user,
                muted,
                deafened,
            } => {
                w.u8(tag::USER_STATE);
                w.u32(*user);
                w.bool(*muted);
                w.bool(*deafened);
            }
            Self::Chat { from, target, text } => {
                w.u8(tag::S_CHAT);
                w.u32(*from);
                w.target(*target);
                w.str(text);
            }
        });
    }

    /// Decodes a frame body (without the length prefix).
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        let msg = match r.u8()? {
            tag::WELCOME => {
                let version = r.u16()?;
                let user_id = r.u32()?;
                let server_name = r.str()?;
                let n = r.u16()?;
                let mut channels = Vec::with_capacity(usize::from(n).min(256));
                for _ in 0..n {
                    channels.push(Channel {
                        id: r.u32()?,
                        name: r.str()?,
                    });
                }
                let n = r.u16()?;
                let mut users = Vec::with_capacity(usize::from(n).min(256));
                for _ in 0..n {
                    users.push(r.user()?);
                }
                Self::Welcome {
                    version,
                    user_id,
                    server_name,
                    channels,
                    users,
                }
            }
            tag::REFUSED => Self::Refused {
                reason: match r.u8()? {
                    1 => RefuseReason::VersionMismatch,
                    2 => RefuseReason::NicknameInvalid,
                    3 => RefuseReason::NicknameTaken,
                    4 => RefuseReason::ServerFull,
                    5 => RefuseReason::Protocol,
                    6 => RefuseReason::Timeout,
                    7 => RefuseReason::AuthFailed,
                    8 => RefuseReason::ServerError,
                    _ => return Err(ControlError::InvalidValue),
                },
            },
            tag::CHALLENGE => Self::Challenge { nonce: r.array()? },
            tag::USER_JOINED => Self::UserJoined(r.user()?),
            tag::USER_LEFT => Self::UserLeft { user: r.u32()? },
            tag::USER_MOVED => Self::UserMoved {
                user: r.u32()?,
                channel: r.u32()?,
            },
            tag::USER_STATE => Self::UserState {
                user: r.u32()?,
                muted: r.bool()?,
                deafened: r.bool()?,
            },
            tag::S_CHAT => Self::Chat {
                from: r.u32()?,
                target: r.target()?,
                text: r.str()?,
            },
            t => return Err(ControlError::UnknownTag(t)),
        };
        r.finish()?;
        Ok(msg)
    }
}

/// Body length from a frame header; rejects frames over [`MAX_CONTROL_FRAME_SIZE`].
pub fn frame_len(header: [u8; FRAME_HEADER_LEN]) -> Result<usize, ControlError> {
    let len = u32::from_be_bytes(header) as usize;
    if len > MAX_CONTROL_FRAME_SIZE {
        return Err(ControlError::TooLarge(len));
    }
    Ok(len)
}

/// Trims and checks a nickname: 1..=32 characters, no control characters.
pub fn validate_nickname(s: &str) -> Option<String> {
    validate_text(s, MAX_NICKNAME_CHARS)
}

/// Trims and checks a chat message: 1..=1000 characters, no control characters.
pub fn validate_chat(s: &str) -> Option<String> {
    validate_text(s, MAX_CHAT_CHARS)
}

/// Trims and checks a channel or server name.
pub fn validate_name(s: &str, max_chars: usize) -> Option<String> {
    validate_text(s, max_chars)
}

fn validate_text(s: &str, max_chars: usize) -> Option<String> {
    let s = s.trim();
    let n = s.chars().count();
    let ok = (1..=max_chars).contains(&n) && !s.chars().any(char::is_control);
    ok.then(|| s.to_owned())
}

fn len_u16(n: usize) -> u16 {
    u16::try_from(n).expect("list longer than u16::MAX")
}

fn frame(out: &mut Vec<u8>, body: impl FnOnce(&mut Writer)) {
    let start = out.len();
    out.extend_from_slice(&[0; FRAME_HEADER_LEN]);
    body(&mut Writer(out));
    let len = out.len() - start - FRAME_HEADER_LEN;
    assert!(
        len <= MAX_CONTROL_FRAME_SIZE,
        "control frame of {len} bytes exceeds the limit"
    );
    out[start..start + FRAME_HEADER_LEN].copy_from_slice(&(len as u32).to_be_bytes());
}

struct Writer<'a>(&'a mut Vec<u8>);

impl Writer<'_> {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn bool(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }
    fn str(&mut self, s: &str) {
        self.u16(len_u16(s.len()));
        self.0.extend_from_slice(s.as_bytes());
    }
    /// Fixed-size field: no length prefix.
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn target(&mut self, t: ChatTarget) {
        self.u8(match t {
            ChatTarget::Server => 0,
            ChatTarget::Channel => 1,
        });
    }
    fn user(&mut self, u: &User) {
        self.u32(u.id);
        self.str(&u.nickname);
        self.u32(u.channel);
        self.bool(u.muted);
        self.bool(u.deafened);
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], ControlError> {
        if self.0.len() < n {
            return Err(ControlError::Truncated);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, ControlError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, ControlError> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }
    fn u32(&mut self) -> Result<u32, ControlError> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }
    fn bool(&mut self) -> Result<bool, ControlError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ControlError::InvalidValue),
        }
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], ControlError> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }
    fn str(&mut self) -> Result<String, ControlError> {
        let n = usize::from(self.u16()?);
        let bytes = self.take(n)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| ControlError::InvalidValue)
    }
    fn target(&mut self) -> Result<ChatTarget, ControlError> {
        match self.u8()? {
            0 => Ok(ChatTarget::Server),
            1 => Ok(ChatTarget::Channel),
            _ => Err(ControlError::InvalidValue),
        }
    }
    fn user(&mut self) -> Result<User, ControlError> {
        Ok(User {
            id: self.u32()?,
            nickname: self.str()?,
            channel: self.u32()?,
            muted: self.bool()?,
            deafened: self.bool()?,
        })
    }
    fn finish(&self) -> Result<(), ControlError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ControlError::Trailing)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(frame: &[u8]) -> &[u8] {
        let len = frame_len(frame[..4].try_into().unwrap()).unwrap();
        assert_eq!(len, frame.len() - 4);
        &frame[4..]
    }

    fn user(id: u32, nick: &str) -> User {
        User {
            id,
            nickname: nick.into(),
            channel: 2,
            muted: id % 2 == 0,
            deafened: false,
        }
    }

    #[test]
    fn client_messages_round_trip() {
        for msg in [
            ClientMsg::Hello {
                version: CONTROL_VERSION,
                nickname: "Алихан".into(),
                public_key: [7; 32],
            },
            ClientMsg::Authenticate { signature: [9; 64] },
            ClientMsg::Join { channel: 7 },
            ClientMsg::SetState {
                muted: true,
                deafened: false,
            },
            ClientMsg::Chat {
                target: ChatTarget::Channel,
                text: "привет".into(),
            },
        ] {
            let mut out = Vec::new();
            msg.encode_frame(&mut out);
            assert_eq!(ClientMsg::decode(body(&out)), Ok(msg));
        }
    }

    #[test]
    fn server_messages_round_trip() {
        for msg in [
            ServerMsg::Welcome {
                version: CONTROL_VERSION,
                user_id: 3,
                server_name: "Северный ветер".into(),
                channels: vec![
                    Channel {
                        id: 1,
                        name: "Лобби".into(),
                    },
                    Channel {
                        id: 2,
                        name: "Рейд".into(),
                    },
                ],
                users: vec![user(3, "Вы"), user(4, "Ерлан")],
            },
            ServerMsg::Refused {
                reason: RefuseReason::NicknameTaken,
            },
            ServerMsg::Refused {
                reason: RefuseReason::AuthFailed,
            },
            ServerMsg::Challenge { nonce: [5; 32] },
            ServerMsg::UserJoined(user(9, "x")),
            ServerMsg::UserLeft { user: 9 },
            ServerMsg::UserMoved {
                user: 9,
                channel: 1,
            },
            ServerMsg::UserState {
                user: 9,
                muted: false,
                deafened: true,
            },
            ServerMsg::Chat {
                from: 4,
                target: ChatTarget::Server,
                text: "gg".into(),
            },
        ] {
            let mut out = Vec::new();
            msg.encode_frame(&mut out);
            assert_eq!(ServerMsg::decode(body(&out)), Ok(msg));
        }
    }

    #[test]
    fn rejects_malformed_bodies() {
        assert_eq!(ClientMsg::decode(&[]), Err(ControlError::Truncated));
        assert_eq!(
            ClientMsg::decode(&[0x7F]),
            Err(ControlError::UnknownTag(0x7F))
        );
        // Server tag on the client side.
        assert_eq!(
            ClientMsg::decode(&[0x84, 0, 0, 0, 1]),
            Err(ControlError::UnknownTag(0x84))
        );
        // Trailing byte.
        assert_eq!(
            ClientMsg::decode(&[0x02, 0, 0, 0, 1, 0]),
            Err(ControlError::Trailing)
        );
        // Bool other than 0/1.
        assert_eq!(
            ClientMsg::decode(&[0x03, 2, 0]),
            Err(ControlError::InvalidValue)
        );
        // String longer than the body.
        assert_eq!(
            ClientMsg::decode(&[0x01, 0, 2, 0, 9, b'a']),
            Err(ControlError::Truncated)
        );
        // Invalid UTF-8.
        let mut bad = vec![0x01, 0, 2, 0, 1, 0xFF];
        bad.extend_from_slice(&[0; 32]);
        assert_eq!(ClientMsg::decode(&bad), Err(ControlError::InvalidValue));
        // Version 1 Hello (no public key) is truncated for the full decoder...
        assert_eq!(
            ClientMsg::decode(&[0x01, 0, 1, 0, 1, b'a']),
            Err(ControlError::Truncated)
        );
        // Short signature.
        assert_eq!(
            ClientMsg::decode(&[0x05, 1, 2, 3]),
            Err(ControlError::Truncated)
        );
        // A huge list count with no items is truncated, not a huge allocation.
        assert_eq!(
            ServerMsg::decode(&[0x81, 0, 1, 0, 0, 0, 1, 0, 0, 0xFF, 0xFF]),
            Err(ControlError::Truncated)
        );
    }

    #[test]
    fn hello_version_is_read_from_any_hello() {
        // ...but its version is still visible, so it can be refused as a mismatch.
        assert_eq!(hello_version(&[0x01, 0, 1, 0, 1, b'a']), Some(1));
        let mut out = Vec::new();
        ClientMsg::Hello {
            version: CONTROL_VERSION,
            nickname: "x".into(),
            public_key: [0; 32],
        }
        .encode_frame(&mut out);
        assert_eq!(hello_version(&out[4..]), Some(CONTROL_VERSION));
        assert_eq!(hello_version(&[0x02, 0, 2]), None);
        assert_eq!(hello_version(&[0x01, 0]), None);
    }

    #[test]
    fn auth_message_binds_every_input() {
        let m = auth_message(&[1; 32], &[2; 32], &[3; 32]);
        assert!(m.starts_with(b"teamsay/1 client-auth\0"));
        assert_ne!(m, auth_message(&[9; 32], &[2; 32], &[3; 32]));
        assert_ne!(m, auth_message(&[1; 32], &[9; 32], &[3; 32]));
        assert_ne!(m, auth_message(&[1; 32], &[2; 32], &[9; 32]));
    }

    #[test]
    fn frame_length_is_bounded() {
        assert!(frame_len(((MAX_CONTROL_FRAME_SIZE + 1) as u32).to_be_bytes()).is_err());
        assert_eq!(frame_len(16u32.to_be_bytes()), Ok(16));
    }

    #[test]
    fn nickname_rules() {
        assert_eq!(validate_nickname("  Алихан "), Some("Алихан".into()));
        assert_eq!(validate_nickname("   "), None);
        assert_eq!(validate_nickname("a\u{7}b"), None);
        assert_eq!(validate_nickname(&"я".repeat(32)), Some("я".repeat(32)));
        assert_eq!(validate_nickname(&"я".repeat(33)), None);
    }
}
