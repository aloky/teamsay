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
//! After `Welcome` (ADR-0011):
//!
//! - Every client request carries a `request_id` and gets exactly one `Reply` with the
//!   same id: ok, or an [`ErrorCode`]. Events caused by a request precede its reply.
//! - Every state event ([`StateEvent`]) carries a server-wide `revision`, one higher
//!   than the previous. `Welcome` and `Snapshot` give the full state at a revision; a
//!   client that sees a gap asks for a snapshot. Chat is not state and has no revision.
//! - `Ping { token }` is answered by `Pong` with the same token.
//!
//! Frame: `len: u32 BE` (body length, at most [`MAX_CONTROL_FRAME_SIZE`]), then the
//! body: `tag: u8` and the fields in order. Integers are big-endian, `bool` is one
//! byte 0/1, strings are `len: u16 BE` + UTF-8, lists are `count: u16 BE` + items.
//! Trailing bytes in a body are an error.

use crate::MAX_CONTROL_FRAME_SIZE;

/// Control protocol version, sent in `Hello` and `Welcome`. 2: authentication.
/// 3: request ids and replies, event revisions, snapshots, ping. 4: administrators,
/// channel management.
pub const CONTROL_VERSION: u16 = 4;
/// Length prefix of a control frame.
pub const FRAME_HEADER_LEN: usize = 4;

pub const MAX_NICKNAME_CHARS: usize = 32;
pub const MAX_CHANNEL_NAME_CHARS: usize = 40;
/// Keeps a snapshot within one control frame.
pub const MAX_CHANNELS: usize = 200;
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
    /// May manage channels.
    pub admin: bool,
}

/// One-time administrator token. Secret: `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct AdminToken(pub String);

impl std::fmt::Debug for AdminToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AdminToken(..)")
    }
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
    /// Answered by [`ServerMsg::Reply`] with the same id.
    Request {
        /// Chosen by the client; the server only echoes it.
        id: u32,
        request: Request,
    },
    /// Answered by [`ServerMsg::Pong`] with the same token.
    Ping {
        token: u32,
    },
}

/// What a client can ask for after `Welcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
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
    /// The full state again; [`ServerMsg::Snapshot`] arrives before the reply.
    Snapshot,
    /// Administrators only, like the next two.
    CreateChannel {
        name: String,
    },
    RenameChannel {
        channel: u32,
        name: String,
    },
    /// Its users are moved to the first remaining channel.
    DeleteChannel {
        channel: u32,
    },
    /// Become an administrator with a token from the server's command line.
    ClaimAdmin {
        token: AdminToken,
    },
}

/// Why a request was not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// Too many requests; try again in a second.
    RateLimited,
    UnknownChannel,
    /// Chat text empty, too long or with control characters.
    InvalidText,
    /// Administrators only.
    Forbidden,
    /// Channel name empty, too long or with control characters.
    InvalidName,
    /// Another channel has this name (ignoring case).
    NameTaken,
    /// A server keeps at least one channel.
    LastChannel,
    /// [`MAX_CHANNELS`] reached.
    TooManyChannels,
    /// Administrator token wrong, used or expired.
    InvalidToken,
    /// The server failed internally (e.g. its database).
    ServerError,
}

/// Channels and users at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The last state event included; the next event has `revision + 1`.
    pub revision: u64,
    pub channels: Vec<Channel>,
    /// Everyone online, the receiving user included.
    pub users: Vec<User>,
}

/// A change to the state in [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateEvent {
    /// Goes to the end of the list.
    ChannelCreated(Channel),
    ChannelRenamed {
        channel: u32,
        name: String,
    },
    /// Its users have been moved before.
    ChannelDeleted {
        channel: u32,
    },
    UserAdmin {
        user: u32,
        admin: bool,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMsg {
    Welcome {
        version: u16,
        /// The receiving user's id.
        user_id: u32,
        server_name: String,
        snapshot: Snapshot,
    },
    Refused {
        reason: RefuseReason,
    },
    Challenge {
        nonce: Nonce,
    },
    Event {
        revision: u64,
        event: StateEvent,
    },
    Chat {
        from: u32,
        target: ChatTarget,
        text: String,
    },
    Reply {
        id: u32,
        result: Result<(), ErrorCode>,
    },
    Snapshot(Snapshot),
    Pong {
        token: u32,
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
    pub const GET_SNAPSHOT: u8 = 0x06;
    pub const PING: u8 = 0x07;
    pub const CREATE_CHANNEL: u8 = 0x08;
    pub const RENAME_CHANNEL: u8 = 0x09;
    pub const DELETE_CHANNEL: u8 = 0x0A;
    pub const CLAIM_ADMIN: u8 = 0x0B;

    pub const WELCOME: u8 = 0x81;
    pub const REFUSED: u8 = 0x82;
    pub const USER_JOINED: u8 = 0x83;
    pub const USER_LEFT: u8 = 0x84;
    pub const USER_MOVED: u8 = 0x85;
    pub const USER_STATE: u8 = 0x86;
    pub const S_CHAT: u8 = 0x87;
    pub const CHALLENGE: u8 = 0x88;
    pub const PONG: u8 = 0x89;
    pub const REPLY: u8 = 0x8A;
    pub const SNAPSHOT: u8 = 0x8B;
    pub const CHANNEL_CREATED: u8 = 0x8C;
    pub const CHANNEL_RENAMED: u8 = 0x8D;
    pub const CHANNEL_DELETED: u8 = 0x8E;
    pub const USER_ADMIN: u8 = 0x8F;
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
            Self::Request { id, request } => match request {
                Request::Join { channel } => {
                    w.u8(tag::JOIN);
                    w.u32(*id);
                    w.u32(*channel);
                }
                Request::SetState { muted, deafened } => {
                    w.u8(tag::SET_STATE);
                    w.u32(*id);
                    w.bool(*muted);
                    w.bool(*deafened);
                }
                Request::Chat { target, text } => {
                    w.u8(tag::CHAT);
                    w.u32(*id);
                    w.target(*target);
                    w.str(text);
                }
                Request::Snapshot => {
                    w.u8(tag::GET_SNAPSHOT);
                    w.u32(*id);
                }
                Request::CreateChannel { name } => {
                    w.u8(tag::CREATE_CHANNEL);
                    w.u32(*id);
                    w.str(name);
                }
                Request::RenameChannel { channel, name } => {
                    w.u8(tag::RENAME_CHANNEL);
                    w.u32(*id);
                    w.u32(*channel);
                    w.str(name);
                }
                Request::DeleteChannel { channel } => {
                    w.u8(tag::DELETE_CHANNEL);
                    w.u32(*id);
                    w.u32(*channel);
                }
                Request::ClaimAdmin { token } => {
                    w.u8(tag::CLAIM_ADMIN);
                    w.u32(*id);
                    w.str(&token.0);
                }
            },
            Self::Ping { token } => {
                w.u8(tag::PING);
                w.u32(*token);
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
            tag::JOIN => Self::Request {
                id: r.u32()?,
                request: Request::Join { channel: r.u32()? },
            },
            tag::SET_STATE => Self::Request {
                id: r.u32()?,
                request: Request::SetState {
                    muted: r.bool()?,
                    deafened: r.bool()?,
                },
            },
            tag::CHAT => Self::Request {
                id: r.u32()?,
                request: Request::Chat {
                    target: r.target()?,
                    text: r.str()?,
                },
            },
            tag::GET_SNAPSHOT => Self::Request {
                id: r.u32()?,
                request: Request::Snapshot,
            },
            tag::CREATE_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::CreateChannel { name: r.str()? },
            },
            tag::RENAME_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::RenameChannel {
                    channel: r.u32()?,
                    name: r.str()?,
                },
            },
            tag::DELETE_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::DeleteChannel { channel: r.u32()? },
            },
            tag::CLAIM_ADMIN => Self::Request {
                id: r.u32()?,
                request: Request::ClaimAdmin {
                    token: AdminToken(r.str()?),
                },
            },
            tag::PING => Self::Ping { token: r.u32()? },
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
                snapshot,
            } => {
                w.u8(tag::WELCOME);
                w.u16(*version);
                w.u32(*user_id);
                w.str(server_name);
                w.snapshot(snapshot);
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
            Self::Event { revision, event } => match event {
                StateEvent::ChannelCreated(c) => {
                    w.u8(tag::CHANNEL_CREATED);
                    w.u64(*revision);
                    w.u32(c.id);
                    w.str(&c.name);
                }
                StateEvent::ChannelRenamed { channel, name } => {
                    w.u8(tag::CHANNEL_RENAMED);
                    w.u64(*revision);
                    w.u32(*channel);
                    w.str(name);
                }
                StateEvent::ChannelDeleted { channel } => {
                    w.u8(tag::CHANNEL_DELETED);
                    w.u64(*revision);
                    w.u32(*channel);
                }
                StateEvent::UserAdmin { user, admin } => {
                    w.u8(tag::USER_ADMIN);
                    w.u64(*revision);
                    w.u32(*user);
                    w.bool(*admin);
                }
                StateEvent::UserJoined(u) => {
                    w.u8(tag::USER_JOINED);
                    w.u64(*revision);
                    w.user(u);
                }
                StateEvent::UserLeft { user } => {
                    w.u8(tag::USER_LEFT);
                    w.u64(*revision);
                    w.u32(*user);
                }
                StateEvent::UserMoved { user, channel } => {
                    w.u8(tag::USER_MOVED);
                    w.u64(*revision);
                    w.u32(*user);
                    w.u32(*channel);
                }
                StateEvent::UserState {
                    user,
                    muted,
                    deafened,
                } => {
                    w.u8(tag::USER_STATE);
                    w.u64(*revision);
                    w.u32(*user);
                    w.bool(*muted);
                    w.bool(*deafened);
                }
            },
            Self::Chat { from, target, text } => {
                w.u8(tag::S_CHAT);
                w.u32(*from);
                w.target(*target);
                w.str(text);
            }
            Self::Reply { id, result } => {
                w.u8(tag::REPLY);
                w.u32(*id);
                w.u8(match result {
                    Ok(()) => 0,
                    Err(ErrorCode::RateLimited) => 1,
                    Err(ErrorCode::UnknownChannel) => 2,
                    Err(ErrorCode::InvalidText) => 3,
                    Err(ErrorCode::Forbidden) => 4,
                    Err(ErrorCode::InvalidName) => 5,
                    Err(ErrorCode::NameTaken) => 6,
                    Err(ErrorCode::LastChannel) => 7,
                    Err(ErrorCode::TooManyChannels) => 8,
                    Err(ErrorCode::InvalidToken) => 9,
                    Err(ErrorCode::ServerError) => 10,
                });
            }
            Self::Snapshot(s) => {
                w.u8(tag::SNAPSHOT);
                w.snapshot(s);
            }
            Self::Pong { token } => {
                w.u8(tag::PONG);
                w.u32(*token);
            }
        });
    }

    /// Decodes a frame body (without the length prefix).
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        let msg = match r.u8()? {
            tag::WELCOME => Self::Welcome {
                version: r.u16()?,
                user_id: r.u32()?,
                server_name: r.str()?,
                snapshot: r.snapshot()?,
            },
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
            tag::CHANNEL_CREATED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelCreated(Channel {
                    id: r.u32()?,
                    name: r.str()?,
                }),
            },
            tag::CHANNEL_RENAMED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelRenamed {
                    channel: r.u32()?,
                    name: r.str()?,
                },
            },
            tag::CHANNEL_DELETED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelDeleted { channel: r.u32()? },
            },
            tag::USER_ADMIN => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserAdmin {
                    user: r.u32()?,
                    admin: r.bool()?,
                },
            },
            tag::USER_JOINED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserJoined(r.user()?),
            },
            tag::USER_LEFT => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserLeft { user: r.u32()? },
            },
            tag::USER_MOVED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserMoved {
                    user: r.u32()?,
                    channel: r.u32()?,
                },
            },
            tag::USER_STATE => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserState {
                    user: r.u32()?,
                    muted: r.bool()?,
                    deafened: r.bool()?,
                },
            },
            tag::S_CHAT => Self::Chat {
                from: r.u32()?,
                target: r.target()?,
                text: r.str()?,
            },
            tag::REPLY => Self::Reply {
                id: r.u32()?,
                result: match r.u8()? {
                    0 => Ok(()),
                    1 => Err(ErrorCode::RateLimited),
                    2 => Err(ErrorCode::UnknownChannel),
                    3 => Err(ErrorCode::InvalidText),
                    4 => Err(ErrorCode::Forbidden),
                    5 => Err(ErrorCode::InvalidName),
                    6 => Err(ErrorCode::NameTaken),
                    7 => Err(ErrorCode::LastChannel),
                    8 => Err(ErrorCode::TooManyChannels),
                    9 => Err(ErrorCode::InvalidToken),
                    10 => Err(ErrorCode::ServerError),
                    _ => return Err(ControlError::InvalidValue),
                },
            },
            tag::SNAPSHOT => Self::Snapshot(r.snapshot()?),
            tag::PONG => Self::Pong { token: r.u32()? },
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
    fn u64(&mut self, v: u64) {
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
        self.bool(u.admin);
    }
    fn snapshot(&mut self, s: &Snapshot) {
        self.u64(s.revision);
        self.u16(len_u16(s.channels.len()));
        for c in &s.channels {
            self.u32(c.id);
            self.str(&c.name);
        }
        self.u16(len_u16(s.users.len()));
        for u in &s.users {
            self.user(u);
        }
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
    fn u64(&mut self) -> Result<u64, ControlError> {
        Ok(u64::from_be_bytes(self.array()?))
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
            admin: self.bool()?,
        })
    }
    fn snapshot(&mut self) -> Result<Snapshot, ControlError> {
        let revision = self.u64()?;
        let n = self.u16()?;
        let mut channels = Vec::with_capacity(usize::from(n).min(256));
        for _ in 0..n {
            channels.push(Channel {
                id: self.u32()?,
                name: self.str()?,
            });
        }
        let n = self.u16()?;
        let mut users = Vec::with_capacity(usize::from(n).min(256));
        for _ in 0..n {
            users.push(self.user()?);
        }
        Ok(Snapshot {
            revision,
            channels,
            users,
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
            admin: id == 3,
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
            ClientMsg::Request {
                id: 1,
                request: Request::Join { channel: 7 },
            },
            ClientMsg::Request {
                id: 2,
                request: Request::SetState {
                    muted: true,
                    deafened: false,
                },
            },
            ClientMsg::Request {
                id: u32::MAX,
                request: Request::Chat {
                    target: ChatTarget::Channel,
                    text: "привет".into(),
                },
            },
            ClientMsg::Request {
                id: 4,
                request: Request::Snapshot,
            },
            ClientMsg::Request {
                id: 5,
                request: Request::CreateChannel {
                    name: "Рейд".into(),
                },
            },
            ClientMsg::Request {
                id: 6,
                request: Request::RenameChannel {
                    channel: 2,
                    name: "AFK".into(),
                },
            },
            ClientMsg::Request {
                id: 7,
                request: Request::DeleteChannel { channel: 2 },
            },
            ClientMsg::Request {
                id: 8,
                request: Request::ClaimAdmin {
                    token: AdminToken("abc".into()),
                },
            },
            ClientMsg::Ping { token: 5 },
        ] {
            let mut out = Vec::new();
            msg.encode_frame(&mut out);
            assert_eq!(ClientMsg::decode(body(&out)), Ok(msg));
        }
    }

    #[test]
    fn server_messages_round_trip() {
        let event = |event| ServerMsg::Event {
            revision: u64::MAX - 1,
            event,
        };
        let snapshot = Snapshot {
            revision: 1 << 40,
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
        };
        for msg in [
            ServerMsg::Welcome {
                version: CONTROL_VERSION,
                user_id: 3,
                server_name: "Северный ветер".into(),
                snapshot: snapshot.clone(),
            },
            ServerMsg::Snapshot(snapshot),
            ServerMsg::Refused {
                reason: RefuseReason::NicknameTaken,
            },
            ServerMsg::Refused {
                reason: RefuseReason::AuthFailed,
            },
            ServerMsg::Challenge { nonce: [5; 32] },
            event(StateEvent::UserJoined(user(9, "x"))),
            event(StateEvent::UserLeft { user: 9 }),
            event(StateEvent::ChannelCreated(Channel {
                id: 5,
                name: "Новый".into(),
            })),
            event(StateEvent::ChannelRenamed {
                channel: 5,
                name: "Другой".into(),
            }),
            event(StateEvent::ChannelDeleted { channel: 5 }),
            event(StateEvent::UserAdmin {
                user: 9,
                admin: true,
            }),
            event(StateEvent::UserMoved {
                user: 9,
                channel: 1,
            }),
            event(StateEvent::UserState {
                user: 9,
                muted: false,
                deafened: true,
            }),
            ServerMsg::Reply {
                id: 7,
                result: Ok(()),
            },
            ServerMsg::Reply {
                id: 8,
                result: Err(ErrorCode::RateLimited),
            },
            ServerMsg::Reply {
                id: 9,
                result: Err(ErrorCode::UnknownChannel),
            },
            ServerMsg::Reply {
                id: 10,
                result: Err(ErrorCode::InvalidText),
            },
            ServerMsg::Pong { token: 5 },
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
    fn every_error_code_round_trips() {
        for code in [
            ErrorCode::RateLimited,
            ErrorCode::UnknownChannel,
            ErrorCode::InvalidText,
            ErrorCode::Forbidden,
            ErrorCode::InvalidName,
            ErrorCode::NameTaken,
            ErrorCode::LastChannel,
            ErrorCode::TooManyChannels,
            ErrorCode::InvalidToken,
            ErrorCode::ServerError,
        ] {
            let msg = ServerMsg::Reply {
                id: 1,
                result: Err(code),
            };
            let mut out = Vec::new();
            msg.encode_frame(&mut out);
            assert_eq!(ServerMsg::decode(body(&out)), Ok(msg));
        }
    }

    #[test]
    fn the_largest_snapshot_fits_a_frame() {
        let channel = |id| Channel {
            id,
            name: "😀".repeat(MAX_CHANNEL_NAME_CHARS),
        };
        let msg = ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id: 1,
            server_name: "😀".repeat(MAX_SERVER_NAME_CHARS),
            snapshot: Snapshot {
                revision: 1,
                channels: (0..MAX_CHANNELS as u32).map(channel).collect(),
                users: (0..200)
                    .map(|id| user(id, &"😀".repeat(MAX_NICKNAME_CHARS)))
                    .collect(),
            },
        };
        msg.encode_frame(&mut Vec::new()); // panics if too large
    }

    #[test]
    fn debug_does_not_print_the_admin_token() {
        let r = Request::ClaimAdmin {
            token: AdminToken("s3cret".into()),
        };
        assert!(!format!("{r:?}").contains("s3cret"));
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
            ClientMsg::decode(&[0x02, 0, 0, 0, 9, 0, 0, 0, 1, 0]),
            Err(ControlError::Trailing)
        );
        // Bool other than 0/1.
        assert_eq!(
            ClientMsg::decode(&[0x03, 0, 0, 0, 9, 2, 0]),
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
            ServerMsg::decode(&[0x8B, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF, 0xFF]),
            Err(ControlError::Truncated)
        );
        // Unknown error code in a reply.
        assert_eq!(
            ServerMsg::decode(&[0x8A, 0, 0, 0, 1, 0xEE]),
            Err(ControlError::InvalidValue)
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
