//! Control messages on the reliable QUIC stream (ADR-0005).
//!
//! After the QUIC handshake the client opens one bidirectional stream:
//!
//! ```text
//! client: Hello { version, nickname, public_key, card }
//! server: Challenge { nonce }                       (or Refused, then close)
//! client: Authenticate { signature, password }      over auth_message(...)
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
//! Chat and voice are sealed by the clients (ADR-0031). The server passes them on together
//! with the keys, each wrapped for one receiver, and can read neither.
//!
//! After `Welcome` (ADR-0011):
//!
//! - Every client request carries a `request_id` and gets exactly one `Reply` with the
//!   same id: ok, or an [`ErrorCode`]. Events caused by a request precede its reply.
//! - Every state event ([`StateEvent`]) carries a server-wide `revision`, one higher
//!   than the previous. `Welcome` and `Snapshot` give the full state at a revision; a
//!   client that sees a gap asks for a snapshot. Chat is not state and has no revision.
//! - `Ping { token }` is answered by `Pong` with the same token.
//! - `Active` has no answer. A client sends it now and then while its user speaks or uses
//!   the computer; who does not is moved to the AFK channel, if there is one (ADR-0017).
//!
//! Frame: `len: u32 BE` (body length, at most [`MAX_CONTROL_FRAME_SIZE`]), then the
//! body: `tag: u8` and the fields in order. Integers are big-endian, `bool` is one
//! byte 0/1, strings are `len: u16 BE` + UTF-8, lists are `count: u16 BE` + items.
//! Trailing bytes in a body are an error.

pub mod lobby;
pub mod upkeep;

use crate::MAX_CONTROL_FRAME_SIZE;
use crate::channel::{ChannelIcon, ChannelSettings, Password};
use crate::moderation::{
    AuditAction, AuditEntry, Ban, Permissions, Role, RoleId, RoleSettings, Roles,
};

/// Control protocol version, sent in `Hello` and `Welcome`. 2: authentication.
/// 3: request ids and replies, event revisions, snapshots, ping. 4: administrators,
/// channel management. 5: roles, kick, ban, server mute, audit log. 6: channel icons,
/// limits, passwords, access and order, AFK channels, server password, custom roles.
/// 7: end-to-end encryption of voice and chat.
pub const CONTROL_VERSION: u16 = 7;
/// Length prefix of a control frame.
pub const FRAME_HEADER_LEN: usize = 4;

pub const MAX_NICKNAME_CHARS: usize = 32;
pub const MAX_CHANNEL_NAME_CHARS: usize = 40;
/// Keeps a snapshot within one control frame.
pub const MAX_CHANNELS: usize = 200;
pub const MAX_SERVER_NAME_CHARS: usize = 64;
pub const MAX_CHAT_CHARS: usize = 1000;
/// Of a sealed chat message: four bytes for a character at most, and the tag.
pub const MAX_CHAT_BODY: usize = MAX_CHAT_CHARS * 4 + 16;

/// Ed25519 public key.
pub type PublicKey = [u8; 32];
/// Ed25519 signature.
pub type Signature = [u8; 64];
/// Server challenge.
pub type Nonce = [u8; 32];

/// A 32-byte key encrypted for one receiver, with its tag.
pub type WrappedKey = [u8; 48];

/// With what others encrypt for a user during one connection (ADR-0031).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SealCard {
    /// X25519, new for every connection.
    pub key: [u8; 32],
    /// By the user's identity key, over `key` and the certificate of the server. Clients
    /// check it; the server cannot make one.
    pub signature: Signature,
}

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
    pub settings: ChannelSettings,
    /// Has a password.
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Also the `sender_id` of this user's voice datagrams.
    pub id: u32,
    pub nickname: String,
    pub channel: u32,
    pub muted: bool,
    pub deafened: bool,
    /// Silenced by a moderator: voice is not relayed, whatever `muted` says.
    pub server_muted: bool,
    pub role: RoleId,
    /// Who this is on every server.
    pub identity: PublicKey,
    pub card: SealCard,
}

/// One-time token that makes a user the server's owner. Secret: `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnerToken(pub String);

impl std::fmt::Debug for OwnerToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnerToken(..)")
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
    Banned {
        /// Unix time in seconds, 0: forever.
        until: u64,
    },
    /// The server's password is missing or wrong. Who gave it once is not asked again
    /// until it changes.
    PasswordNeeded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMsg {
    Hello {
        version: u16,
        nickname: String,
        public_key: PublicKey,
        card: SealCard,
    },
    Authenticate {
        signature: Signature,
        /// Of the server; empty if none was asked for yet.
        password: Password,
    },
    /// Answered by [`ServerMsg::Reply`] with the same id.
    Request {
        /// Chosen by the client; the server only echoes it.
        id: u32,
        request: Request,
    },
    /// Answered by [`ServerMsg::Pong`] with the same token.
    Ping { token: u32 },
    /// The user is not away.
    Active,
    /// The key of the user's voice from now on, for others in the channel. No answer.
    VoiceKey {
        /// See [`Request::Chat`].
        counter: u64,
        id: u32,
        keys: Vec<(u32, WrappedKey)>,
    },
}

/// What a client can ask for after `Welcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Into a channel with a password: only for who may edit channels, or who gave the
    /// password before. Others need `Enter`.
    Join {
        channel: u32,
    },
    /// `Join` with the password. The server remembers that it was right until the password
    /// changes or the server restarts.
    Enter {
        channel: u32,
        password: Password,
    },
    SetState {
        muted: bool,
        deafened: bool,
    },
    Chat {
        target: ChatTarget,
        /// Higher in every message with wrapped keys of one connection.
        counter: u64,
        /// The encrypted text.
        body: Vec<u8>,
        /// Its key for every receiver, the sender included.
        keys: Vec<(u32, WrappedKey)>,
    },
    /// The full state again; [`ServerMsg::Snapshot`] arrives before the reply.
    Snapshot,
    /// Needs a role that allows it, like every request below but `ClaimOwner`
    /// (see [`crate::moderation`]).
    CreateChannel {
        settings: ChannelSettings,
        /// Empty: none.
        password: Password,
    },
    EditChannel {
        channel: u32,
        settings: ChannelSettings,
        /// `None`: as it is; empty: none from now on.
        password: Option<Password>,
    },
    /// Puts a channel at the place `to` of the list, counted from 0.
    MoveChannel {
        channel: u32,
        to: u16,
    },
    /// Its users are moved to where new ones enter: the first channel with room that is
    /// not for being away.
    DeleteChannel {
        channel: u32,
    },
    /// Become the owner with a token from the server's command line. A previous owner
    /// gets the highest role.
    ClaimOwner {
        token: OwnerToken,
    },
    /// Giving [`RoleId::OWNER`] hands over ownership: the giver gets the highest role.
    SetRole {
        user: u32,
        role: RoleId,
    },
    /// At the end of the list, so below every other.
    CreateRole(RoleSettings),
    EditRole(Role),
    /// To the place `to` of the list, counted from 0.
    MoveRole {
        role: RoleId,
        to: u16,
    },
    /// Its users get the default role. The default role itself cannot be deleted.
    DeleteRole {
        role: RoleId,
    },
    /// The role of everyone who was not given another one.
    SetDefaultRole {
        role: RoleId,
    },
    /// Silences a user for everyone, or lifts that. Survives reconnects.
    SetServerMute {
        user: u32,
        muted: bool,
    },
    /// Disconnects a user, who may come back.
    Kick {
        user: u32,
        reason: String,
    },
    /// Disconnects a user and refuses the identity from now on.
    Ban {
        user: u32,
        /// 0: forever.
        minutes: u32,
        reason: String,
    },
    Unban {
        user: u32,
    },
    /// For everyone who connects from now on; empty: none.
    SetServerPassword {
        password: Password,
    },
    /// Bans in force, newest first; [`ServerMsg::Bans`] arrives before the reply.
    ListBans {
        /// Only entries with a lower id; 0: from the newest.
        before: u32,
    },
    /// Administrative actions, likewise as [`ServerMsg::Audit`].
    ListAudit {
        before: u32,
    },
}

/// Why a request was not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// Too many requests; try again in a second.
    RateLimited,
    UnknownChannel,
    /// Sealed chat message too short or too long; or a reason too long or with control
    /// characters.
    InvalidText,
    /// The user's role does not allow this, or not on that user.
    Forbidden,
    /// Channel name empty, too long or with control characters.
    InvalidName,
    /// Another channel has this name (ignoring case).
    NameTaken,
    /// A server keeps at least one channel.
    LastChannel,
    /// [`MAX_CHANNELS`] reached.
    TooManyChannels,
    /// Owner token wrong, used or expired.
    InvalidToken,
    /// The server failed internally (e.g. its database).
    ServerError,
    /// No such user, or not online where that is needed.
    UnknownUser,
    /// As many people in the channel as it allows.
    ChannelFull,
    /// The channel's password is missing or wrong.
    WrongPassword,
    /// A server keeps at least one channel without a password and for every role, for newcomers.
    LastOpenChannel,
    /// No such role.
    UnknownRole,
    /// `MAX_ROLES` reached.
    TooManyRoles,
    /// The default role cannot be deleted.
    DefaultRole,
}

/// Why a user is no longer online.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveCause {
    Left,
    Kicked,
    Banned,
}

/// Channels and users at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The last state event included; the next event has `revision + 1`.
    pub revision: u64,
    /// The server has a password.
    pub locked: bool,
    pub roles: Roles,
    pub channels: Vec<Channel>,
    /// Everyone online, the receiving user included.
    pub users: Vec<User>,
}

/// A change to the state in [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateEvent {
    /// Goes to the end of the list.
    ChannelCreated(Channel),
    /// New settings, the same place in the list.
    ChannelChanged(Channel),
    /// Now at the place `to` of the list, counted from 0.
    ChannelMoved {
        channel: u32,
        to: u16,
    },
    /// Its users have been moved before.
    ChannelDeleted {
        channel: u32,
    },
    ServerLocked {
        locked: bool,
    },
    /// Replaces all of them.
    RolesChanged(Roles),
    UserRole {
        user: u32,
        role: RoleId,
    },
    UserServerMuted {
        user: u32,
        muted: bool,
    },
    UserJoined(User),
    UserLeft {
        user: u32,
        cause: LeaveCause,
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
        counter: u64,
        body: Vec<u8>,
        /// Of `body`, for the receiving user.
        key: WrappedKey,
    },
    /// From [`ClientMsg::VoiceKey`], what is for the receiving user.
    VoiceKey {
        from: u32,
        counter: u64,
        id: u32,
        key: WrappedKey,
    },
    Reply {
        id: u32,
        result: Result<(), ErrorCode>,
    },
    Snapshot(Snapshot),
    /// At most [`crate::moderation::PAGE_SIZE`] entries; fewer means there are no more.
    Bans {
        /// As in the request.
        before: u32,
        bans: Vec<Ban>,
    },
    Audit {
        before: u32,
        entries: Vec<AuditEntry>,
    },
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
    pub const EDIT_CHANNEL: u8 = 0x09;
    pub const DELETE_CHANNEL: u8 = 0x0A;
    pub const CLAIM_OWNER: u8 = 0x0B;
    pub const SET_ROLE: u8 = 0x0C;
    pub const SET_SERVER_MUTE: u8 = 0x0D;
    pub const KICK: u8 = 0x0E;
    pub const BAN: u8 = 0x0F;
    pub const UNBAN: u8 = 0x10;
    pub const LIST_BANS: u8 = 0x11;
    pub const LIST_AUDIT: u8 = 0x12;
    pub const MOVE_CHANNEL: u8 = 0x13;
    pub const ACTIVE: u8 = 0x14;
    pub const ENTER: u8 = 0x15;
    pub const SET_SERVER_PASSWORD: u8 = 0x16;
    pub const CREATE_ROLE: u8 = 0x17;
    pub const EDIT_ROLE: u8 = 0x18;
    pub const MOVE_ROLE: u8 = 0x19;
    pub const DELETE_ROLE: u8 = 0x1A;
    pub const SET_DEFAULT_ROLE: u8 = 0x1B;
    pub const VOICE_KEY: u8 = 0x1C;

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
    pub const CHANNEL_CHANGED: u8 = 0x8D;
    pub const CHANNEL_DELETED: u8 = 0x8E;
    pub const USER_ROLE: u8 = 0x8F;
    pub const USER_SERVER_MUTED: u8 = 0x90;
    pub const BANS: u8 = 0x91;
    pub const AUDIT: u8 = 0x92;
    pub const CHANNEL_MOVED: u8 = 0x93;
    pub const SERVER_LOCKED: u8 = 0x94;
    pub const ROLES_CHANGED: u8 = 0x95;
    pub const S_VOICE_KEY: u8 = 0x96;
}

impl ClientMsg {
    /// Appends one frame (length prefix included) to `out`.
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w| match self {
            Self::Hello {
                version,
                nickname,
                public_key,
                card,
            } => {
                w.u8(tag::HELLO);
                w.u16(*version);
                w.str(nickname);
                w.bytes(public_key);
                w.card(card);
            }
            Self::Authenticate {
                signature,
                password,
            } => {
                w.u8(tag::AUTHENTICATE);
                w.bytes(signature);
                w.str(&password.0);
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
                Request::Chat {
                    target,
                    counter,
                    body,
                    keys,
                } => {
                    w.u8(tag::CHAT);
                    w.u32(*id);
                    w.target(*target);
                    w.u64(*counter);
                    w.blob(body);
                    w.keys(keys);
                }
                Request::Snapshot => {
                    w.u8(tag::GET_SNAPSHOT);
                    w.u32(*id);
                }
                Request::Enter { channel, password } => {
                    w.u8(tag::ENTER);
                    w.u32(*id);
                    w.u32(*channel);
                    w.str(&password.0);
                }
                Request::CreateChannel { settings, password } => {
                    w.u8(tag::CREATE_CHANNEL);
                    w.u32(*id);
                    w.settings(settings);
                    w.str(&password.0);
                }
                Request::EditChannel {
                    channel,
                    settings,
                    password,
                } => {
                    w.u8(tag::EDIT_CHANNEL);
                    w.u32(*id);
                    w.u32(*channel);
                    w.settings(settings);
                    w.bool(password.is_some());
                    if let Some(p) = password {
                        w.str(&p.0);
                    }
                }
                Request::MoveChannel { channel, to } => {
                    w.u8(tag::MOVE_CHANNEL);
                    w.u32(*id);
                    w.u32(*channel);
                    w.u16(*to);
                }
                Request::DeleteChannel { channel } => {
                    w.u8(tag::DELETE_CHANNEL);
                    w.u32(*id);
                    w.u32(*channel);
                }
                Request::ClaimOwner { token } => {
                    w.u8(tag::CLAIM_OWNER);
                    w.u32(*id);
                    w.str(&token.0);
                }
                Request::SetRole { user, role } => {
                    w.u8(tag::SET_ROLE);
                    w.u32(*id);
                    w.u32(*user);
                    w.u32(role.0);
                }
                Request::CreateRole(settings) => {
                    w.u8(tag::CREATE_ROLE);
                    w.u32(*id);
                    w.role_settings(settings);
                }
                Request::EditRole(role) => {
                    w.u8(tag::EDIT_ROLE);
                    w.u32(*id);
                    w.role(role);
                }
                Request::MoveRole { role, to } => {
                    w.u8(tag::MOVE_ROLE);
                    w.u32(*id);
                    w.u32(role.0);
                    w.u16(*to);
                }
                Request::DeleteRole { role } => {
                    w.u8(tag::DELETE_ROLE);
                    w.u32(*id);
                    w.u32(role.0);
                }
                Request::SetDefaultRole { role } => {
                    w.u8(tag::SET_DEFAULT_ROLE);
                    w.u32(*id);
                    w.u32(role.0);
                }
                Request::SetServerMute { user, muted } => {
                    w.u8(tag::SET_SERVER_MUTE);
                    w.u32(*id);
                    w.u32(*user);
                    w.bool(*muted);
                }
                Request::Kick { user, reason } => {
                    w.u8(tag::KICK);
                    w.u32(*id);
                    w.u32(*user);
                    w.str(reason);
                }
                Request::Ban {
                    user,
                    minutes,
                    reason,
                } => {
                    w.u8(tag::BAN);
                    w.u32(*id);
                    w.u32(*user);
                    w.u32(*minutes);
                    w.str(reason);
                }
                Request::Unban { user } => {
                    w.u8(tag::UNBAN);
                    w.u32(*id);
                    w.u32(*user);
                }
                Request::SetServerPassword { password } => {
                    w.u8(tag::SET_SERVER_PASSWORD);
                    w.u32(*id);
                    w.str(&password.0);
                }
                Request::ListBans { before } => {
                    w.u8(tag::LIST_BANS);
                    w.u32(*id);
                    w.u32(*before);
                }
                Request::ListAudit { before } => {
                    w.u8(tag::LIST_AUDIT);
                    w.u32(*id);
                    w.u32(*before);
                }
            },
            Self::Ping { token } => {
                w.u8(tag::PING);
                w.u32(*token);
            }
            Self::Active => w.u8(tag::ACTIVE),
            Self::VoiceKey { counter, id, keys } => {
                w.u8(tag::VOICE_KEY);
                w.u64(*counter);
                w.u32(*id);
                w.keys(keys);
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
                card: r.card()?,
            },
            tag::AUTHENTICATE => Self::Authenticate {
                signature: r.array()?,
                password: Password(r.str()?),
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
                    counter: r.u64()?,
                    body: r.blob()?,
                    keys: r.keys()?,
                },
            },
            tag::GET_SNAPSHOT => Self::Request {
                id: r.u32()?,
                request: Request::Snapshot,
            },
            tag::CREATE_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::CreateChannel {
                    settings: r.settings()?,
                    password: Password(r.str()?),
                },
            },
            tag::ENTER => Self::Request {
                id: r.u32()?,
                request: Request::Enter {
                    channel: r.u32()?,
                    password: Password(r.str()?),
                },
            },
            tag::EDIT_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::EditChannel {
                    channel: r.u32()?,
                    settings: r.settings()?,
                    password: match r.bool()? {
                        true => Some(Password(r.str()?)),
                        false => None,
                    },
                },
            },
            tag::MOVE_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::MoveChannel {
                    channel: r.u32()?,
                    to: r.u16()?,
                },
            },
            tag::DELETE_CHANNEL => Self::Request {
                id: r.u32()?,
                request: Request::DeleteChannel { channel: r.u32()? },
            },
            tag::CLAIM_OWNER => Self::Request {
                id: r.u32()?,
                request: Request::ClaimOwner {
                    token: OwnerToken(r.str()?),
                },
            },
            tag::SET_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::SetRole {
                    user: r.u32()?,
                    role: r.role_id()?,
                },
            },
            tag::CREATE_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::CreateRole(r.role_settings()?),
            },
            tag::EDIT_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::EditRole(r.role()?),
            },
            tag::MOVE_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::MoveRole {
                    role: r.role_id()?,
                    to: r.u16()?,
                },
            },
            tag::DELETE_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::DeleteRole { role: r.role_id()? },
            },
            tag::SET_DEFAULT_ROLE => Self::Request {
                id: r.u32()?,
                request: Request::SetDefaultRole { role: r.role_id()? },
            },
            tag::SET_SERVER_MUTE => Self::Request {
                id: r.u32()?,
                request: Request::SetServerMute {
                    user: r.u32()?,
                    muted: r.bool()?,
                },
            },
            tag::KICK => Self::Request {
                id: r.u32()?,
                request: Request::Kick {
                    user: r.u32()?,
                    reason: r.str()?,
                },
            },
            tag::BAN => Self::Request {
                id: r.u32()?,
                request: Request::Ban {
                    user: r.u32()?,
                    minutes: r.u32()?,
                    reason: r.str()?,
                },
            },
            tag::UNBAN => Self::Request {
                id: r.u32()?,
                request: Request::Unban { user: r.u32()? },
            },
            tag::SET_SERVER_PASSWORD => Self::Request {
                id: r.u32()?,
                request: Request::SetServerPassword {
                    password: Password(r.str()?),
                },
            },
            tag::LIST_BANS => Self::Request {
                id: r.u32()?,
                request: Request::ListBans { before: r.u32()? },
            },
            tag::LIST_AUDIT => Self::Request {
                id: r.u32()?,
                request: Request::ListAudit { before: r.u32()? },
            },
            tag::PING => Self::Ping { token: r.u32()? },
            tag::ACTIVE => Self::Active,
            tag::VOICE_KEY => Self::VoiceKey {
                counter: r.u64()?,
                id: r.u32()?,
                keys: r.keys()?,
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
                    RefuseReason::Banned { .. } => 9,
                    RefuseReason::PasswordNeeded => 10,
                });
                if let RefuseReason::Banned { until } = reason {
                    w.u64(*until);
                }
            }
            Self::Challenge { nonce } => {
                w.u8(tag::CHALLENGE);
                w.bytes(nonce);
            }
            Self::Event { revision, event } => match event {
                StateEvent::ChannelCreated(c) => {
                    w.u8(tag::CHANNEL_CREATED);
                    w.u64(*revision);
                    w.channel(c);
                }
                StateEvent::ChannelChanged(c) => {
                    w.u8(tag::CHANNEL_CHANGED);
                    w.u64(*revision);
                    w.channel(c);
                }
                StateEvent::ChannelMoved { channel, to } => {
                    w.u8(tag::CHANNEL_MOVED);
                    w.u64(*revision);
                    w.u32(*channel);
                    w.u16(*to);
                }
                StateEvent::ChannelDeleted { channel } => {
                    w.u8(tag::CHANNEL_DELETED);
                    w.u64(*revision);
                    w.u32(*channel);
                }
                StateEvent::ServerLocked { locked } => {
                    w.u8(tag::SERVER_LOCKED);
                    w.u64(*revision);
                    w.bool(*locked);
                }
                StateEvent::RolesChanged(roles) => {
                    w.u8(tag::ROLES_CHANGED);
                    w.u64(*revision);
                    w.roles(roles);
                }
                StateEvent::UserRole { user, role } => {
                    w.u8(tag::USER_ROLE);
                    w.u64(*revision);
                    w.u32(*user);
                    w.u32(role.0);
                }
                StateEvent::UserServerMuted { user, muted } => {
                    w.u8(tag::USER_SERVER_MUTED);
                    w.u64(*revision);
                    w.u32(*user);
                    w.bool(*muted);
                }
                StateEvent::UserJoined(u) => {
                    w.u8(tag::USER_JOINED);
                    w.u64(*revision);
                    w.user(u);
                }
                StateEvent::UserLeft { user, cause } => {
                    w.u8(tag::USER_LEFT);
                    w.u64(*revision);
                    w.u32(*user);
                    w.u8(match cause {
                        LeaveCause::Left => 0,
                        LeaveCause::Kicked => 1,
                        LeaveCause::Banned => 2,
                    });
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
            Self::Chat {
                from,
                target,
                counter,
                body,
                key,
            } => {
                w.u8(tag::S_CHAT);
                w.u32(*from);
                w.target(*target);
                w.u64(*counter);
                w.blob(body);
                w.bytes(key);
            }
            Self::VoiceKey {
                from,
                counter,
                id,
                key,
            } => {
                w.u8(tag::S_VOICE_KEY);
                w.u32(*from);
                w.u64(*counter);
                w.u32(*id);
                w.bytes(key);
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
                    Err(ErrorCode::UnknownUser) => 11,
                    Err(ErrorCode::ChannelFull) => 12,
                    Err(ErrorCode::WrongPassword) => 13,
                    Err(ErrorCode::LastOpenChannel) => 14,
                    Err(ErrorCode::UnknownRole) => 15,
                    Err(ErrorCode::TooManyRoles) => 16,
                    Err(ErrorCode::DefaultRole) => 17,
                });
            }
            Self::Snapshot(s) => {
                w.u8(tag::SNAPSHOT);
                w.snapshot(s);
            }
            Self::Bans { before, bans } => {
                w.u8(tag::BANS);
                w.u32(*before);
                w.u16(len_u16(bans.len()));
                for b in bans {
                    w.u32(b.id);
                    w.u32(b.user);
                    w.str(&b.nickname);
                    w.u64(b.until);
                    w.str(&b.reason);
                    w.str(&b.by);
                }
            }
            Self::Audit { before, entries } => {
                w.u8(tag::AUDIT);
                w.u32(*before);
                w.u16(len_u16(entries.len()));
                for e in entries {
                    w.u32(e.id);
                    w.u64(e.time);
                    w.u32(e.actor);
                    w.str(&e.actor_name);
                    w.u8(e.action as u8);
                    w.u32(e.target);
                    w.str(&e.target_name);
                    w.str(&e.detail);
                    w.u32(e.minutes);
                }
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
                    9 => RefuseReason::Banned { until: r.u64()? },
                    10 => RefuseReason::PasswordNeeded,
                    _ => return Err(ControlError::InvalidValue),
                },
            },
            tag::CHALLENGE => Self::Challenge { nonce: r.array()? },
            tag::CHANNEL_CREATED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelCreated(r.channel()?),
            },
            tag::CHANNEL_CHANGED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelChanged(r.channel()?),
            },
            tag::CHANNEL_MOVED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelMoved {
                    channel: r.u32()?,
                    to: r.u16()?,
                },
            },
            tag::CHANNEL_DELETED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ChannelDeleted { channel: r.u32()? },
            },
            tag::SERVER_LOCKED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::ServerLocked { locked: r.bool()? },
            },
            tag::ROLES_CHANGED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::RolesChanged(r.roles()?),
            },
            tag::USER_ROLE => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserRole {
                    user: r.u32()?,
                    role: r.role_id()?,
                },
            },
            tag::USER_SERVER_MUTED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserServerMuted {
                    user: r.u32()?,
                    muted: r.bool()?,
                },
            },
            tag::USER_JOINED => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserJoined(r.user()?),
            },
            tag::USER_LEFT => Self::Event {
                revision: r.u64()?,
                event: StateEvent::UserLeft {
                    user: r.u32()?,
                    cause: match r.u8()? {
                        0 => LeaveCause::Left,
                        1 => LeaveCause::Kicked,
                        2 => LeaveCause::Banned,
                        _ => return Err(ControlError::InvalidValue),
                    },
                },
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
                counter: r.u64()?,
                body: r.blob()?,
                key: r.array()?,
            },
            tag::S_VOICE_KEY => Self::VoiceKey {
                from: r.u32()?,
                counter: r.u64()?,
                id: r.u32()?,
                key: r.array()?,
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
                    11 => Err(ErrorCode::UnknownUser),
                    12 => Err(ErrorCode::ChannelFull),
                    13 => Err(ErrorCode::WrongPassword),
                    14 => Err(ErrorCode::LastOpenChannel),
                    15 => Err(ErrorCode::UnknownRole),
                    16 => Err(ErrorCode::TooManyRoles),
                    17 => Err(ErrorCode::DefaultRole),
                    _ => return Err(ControlError::InvalidValue),
                },
            },
            tag::SNAPSHOT => Self::Snapshot(r.snapshot()?),
            tag::BANS => Self::Bans {
                before: r.u32()?,
                bans: r.list(|r| {
                    Ok(Ban {
                        id: r.u32()?,
                        user: r.u32()?,
                        nickname: r.str()?,
                        until: r.u64()?,
                        reason: r.str()?,
                        by: r.str()?,
                    })
                })?,
            },
            tag::AUDIT => Self::Audit {
                before: r.u32()?,
                entries: r.list(|r| {
                    Ok(AuditEntry {
                        id: r.u32()?,
                        time: r.u64()?,
                        actor: r.u32()?,
                        actor_name: r.str()?,
                        action: *AuditAction::ALL
                            .get(usize::from(r.u8()?))
                            .ok_or(ControlError::InvalidValue)?,
                        target: r.u32()?,
                        target_name: r.str()?,
                        detail: r.str()?,
                        minutes: r.u32()?,
                    })
                })?,
            },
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
        self.bool(u.server_muted);
        self.u32(u.role.0);
        self.bytes(&u.identity);
        self.card(&u.card);
    }
    fn card(&mut self, c: &SealCard) {
        self.bytes(&c.key);
        self.bytes(&c.signature);
    }
    fn blob(&mut self, b: &[u8]) {
        self.u16(len_u16(b.len()));
        self.bytes(b);
    }
    fn keys(&mut self, keys: &[(u32, WrappedKey)]) {
        self.u16(len_u16(keys.len()));
        for (user, key) in keys {
            self.u32(*user);
            self.bytes(key);
        }
    }
    fn settings(&mut self, s: &ChannelSettings) {
        self.str(&s.name);
        self.u8(s.icon as u8);
        self.u8(s.limit);
        self.bool(s.afk);
        self.u16(s.idle_minutes);
        self.bool(s.access.is_some());
        if let Some(roles) = &s.access {
            self.u16(len_u16(roles.len()));
            roles.iter().for_each(|r| self.u32(r.0));
        }
    }
    fn role_settings(&mut self, s: &RoleSettings) {
        self.str(&s.name);
        self.u8(s.color);
        self.u16(s.permissions.bits());
    }
    fn role(&mut self, r: &Role) {
        self.u32(r.id.0);
        self.role_settings(&r.settings);
    }
    fn roles(&mut self, r: &Roles) {
        self.u32(r.default.0);
        self.u16(len_u16(r.list.len()));
        r.list.iter().for_each(|r| self.role(r));
    }
    fn channel(&mut self, c: &Channel) {
        self.u32(c.id);
        self.settings(&c.settings);
        self.bool(c.locked);
    }
    fn snapshot(&mut self, s: &Snapshot) {
        self.u64(s.revision);
        self.bool(s.locked);
        self.roles(&s.roles);
        self.u16(len_u16(s.channels.len()));
        for c in &s.channels {
            self.channel(c);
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
            server_muted: self.bool()?,
            role: self.role_id()?,
            identity: self.array()?,
            card: self.card()?,
        })
    }
    fn card(&mut self) -> Result<SealCard, ControlError> {
        Ok(SealCard {
            key: self.array()?,
            signature: self.array()?,
        })
    }
    fn blob(&mut self) -> Result<Vec<u8>, ControlError> {
        let len = usize::from(self.u16()?);
        Ok(self.take(len)?.to_vec())
    }
    fn keys(&mut self) -> Result<Vec<(u32, WrappedKey)>, ControlError> {
        self.list(|r| Ok((r.u32()?, r.array()?)))
    }
    fn role_id(&mut self) -> Result<RoleId, ControlError> {
        self.u32().map(RoleId)
    }
    fn role_settings(&mut self) -> Result<RoleSettings, ControlError> {
        Ok(RoleSettings {
            name: self.str()?,
            color: self.u8()?,
            permissions: Permissions::from_bits(self.u16()?).ok_or(ControlError::InvalidValue)?,
        })
    }
    fn role(&mut self) -> Result<Role, ControlError> {
        Ok(Role {
            id: self.role_id()?,
            settings: self.role_settings()?,
        })
    }
    fn roles(&mut self) -> Result<Roles, ControlError> {
        Ok(Roles {
            default: self.role_id()?,
            list: self.list(Self::role)?,
        })
    }
    fn settings(&mut self) -> Result<ChannelSettings, ControlError> {
        Ok(ChannelSettings {
            name: self.str()?,
            icon: *ChannelIcon::ALL
                .get(usize::from(self.u8()?))
                .ok_or(ControlError::InvalidValue)?,
            limit: self.u8()?,
            afk: self.bool()?,
            idle_minutes: self.u16()?,
            access: match self.bool()? {
                true => Some(self.list(Self::role_id)?),
                false => None,
            },
        })
    }
    fn channel(&mut self) -> Result<Channel, ControlError> {
        Ok(Channel {
            id: self.u32()?,
            settings: self.settings()?,
            locked: self.bool()?,
        })
    }
    /// `count: u16`, then the items. The count is not trusted for the allocation.
    fn list<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, ControlError>,
    ) -> Result<Vec<T>, ControlError> {
        let n = self.u16()?;
        let mut items = Vec::with_capacity(usize::from(n).min(256));
        for _ in 0..n {
            items.push(item(self)?);
        }
        Ok(items)
    }
    fn snapshot(&mut self) -> Result<Snapshot, ControlError> {
        Ok(Snapshot {
            revision: self.u64()?,
            locked: self.bool()?,
            roles: self.roles()?,
            channels: self.list(Self::channel)?,
            users: self.list(Self::user)?,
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
    use crate::moderation::{MAX_REASON_CHARS, MAX_ROLE_NAME_CHARS, MAX_ROLES, PAGE_SIZE};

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
            muted: id.is_multiple_of(2),
            deafened: false,
            server_muted: id == 4,
            role: if id == 3 {
                RoleId::ADMIN
            } else {
                RoleId::MEMBER
            },
            identity: [id as u8; 32],
            card: card(id as u8),
        }
    }

    fn card(n: u8) -> SealCard {
        SealCard {
            key: [n; 32],
            signature: [n; 64],
        }
    }

    fn channel(id: u32, name: &str) -> Channel {
        Channel {
            id,
            settings: ChannelSettings {
                name: name.into(),
                icon: ChannelIcon::Moon,
                limit: 5,
                afk: id == 2,
                idle_minutes: 300,
                access: (id != 1).then(|| vec![RoleId(7); MAX_ROLES]),
            },
            locked: id == 5,
        }
    }

    fn ban(id: u32) -> Ban {
        Ban {
            id,
            user: 7,
            nickname: "😀".repeat(MAX_NICKNAME_CHARS),
            until: u64::MAX,
            reason: "😀".repeat(MAX_REASON_CHARS),
            by: "😀".repeat(MAX_NICKNAME_CHARS),
        }
    }

    fn audit_entry(action: AuditAction) -> AuditEntry {
        AuditEntry {
            id: 1,
            time: 1 << 40,
            actor: 0,
            actor_name: "😀".repeat(MAX_NICKNAME_CHARS),
            action,
            target: 5,
            target_name: "😀".repeat(MAX_CHANNEL_NAME_CHARS),
            detail: "😀".repeat(MAX_REASON_CHARS),
            minutes: 60,
        }
    }

    #[test]
    fn client_messages_round_trip() {
        for msg in [
            ClientMsg::Hello {
                version: CONTROL_VERSION,
                nickname: "Алихан".into(),
                public_key: [7; 32],
                card: card(3),
            },
            ClientMsg::VoiceKey {
                counter: 1 << 40,
                id: 6,
                keys: vec![(4, [1; 48]), (5, [2; 48])],
            },
            ClientMsg::Authenticate {
                signature: [9; 64],
                password: Password("x".into()),
            },
            ClientMsg::Request {
                id: 3,
                request: Request::SetServerPassword {
                    password: Password("x".into()),
                },
            },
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
                    counter: 9,
                    body: vec![1, 2, 3],
                    keys: vec![(3, [8; 48])],
                },
            },
            ClientMsg::Request {
                id: 4,
                request: Request::Snapshot,
            },
            ClientMsg::Request {
                id: 5,
                request: Request::CreateChannel {
                    settings: channel(0, "Рейд").settings,
                    password: Password("пароль".into()),
                },
            },
            ClientMsg::Request {
                id: 5,
                request: Request::Enter {
                    channel: 7,
                    password: Password("пароль".into()),
                },
            },
            ClientMsg::Request {
                id: 6,
                request: Request::EditChannel {
                    channel: 2,
                    settings: channel(2, "AFK").settings,
                    password: Some(Password::default()),
                },
            },
            ClientMsg::Request {
                id: 6,
                request: Request::EditChannel {
                    channel: 2,
                    settings: channel(2, "AFK").settings,
                    password: None,
                },
            },
            ClientMsg::Request {
                id: 6,
                request: Request::MoveChannel { channel: 2, to: 1 },
            },
            ClientMsg::Request {
                id: 7,
                request: Request::DeleteChannel { channel: 2 },
            },
            ClientMsg::Request {
                id: 8,
                request: Request::ClaimOwner {
                    token: OwnerToken("abc".into()),
                },
            },
            ClientMsg::Request {
                id: 9,
                request: Request::SetRole {
                    user: 4,
                    role: RoleId::MODERATOR,
                },
            },
            ClientMsg::Request {
                id: 10,
                request: Request::SetServerMute {
                    user: 4,
                    muted: true,
                },
            },
            ClientMsg::Request {
                id: 11,
                request: Request::Kick {
                    user: 4,
                    reason: "шум".into(),
                },
            },
            ClientMsg::Request {
                id: 12,
                request: Request::Ban {
                    user: 4,
                    minutes: 60,
                    reason: String::new(),
                },
            },
            ClientMsg::Request {
                id: 13,
                request: Request::Unban { user: 4 },
            },
            ClientMsg::Request {
                id: 14,
                request: Request::ListBans { before: 0 },
            },
            ClientMsg::Request {
                id: 15,
                request: Request::ListAudit { before: 77 },
            },
            ClientMsg::Request {
                id: 16,
                request: Request::CreateRole(Roles::default().list[0].settings.clone()),
            },
            ClientMsg::Request {
                id: 17,
                request: Request::EditRole(Roles::default().list[1].clone()),
            },
            ClientMsg::Request {
                id: 18,
                request: Request::MoveRole {
                    role: RoleId(5),
                    to: 3,
                },
            },
            ClientMsg::Request {
                id: 19,
                request: Request::DeleteRole { role: RoleId(5) },
            },
            ClientMsg::Request {
                id: 20,
                request: Request::SetDefaultRole { role: RoleId(5) },
            },
            ClientMsg::Ping { token: 5 },
            ClientMsg::Active,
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
            locked: true,
            roles: Roles::default(),
            channels: vec![channel(1, "Лобби"), channel(2, "Рейд")],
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
            ServerMsg::Refused {
                reason: RefuseReason::PasswordNeeded,
            },
            event(StateEvent::ServerLocked { locked: true }),
            event(StateEvent::UserJoined(user(9, "x"))),
            ServerMsg::Refused {
                reason: RefuseReason::Banned { until: 1 << 33 },
            },
            event(StateEvent::UserLeft {
                user: 9,
                cause: LeaveCause::Left,
            }),
            event(StateEvent::UserLeft {
                user: 9,
                cause: LeaveCause::Kicked,
            }),
            event(StateEvent::UserLeft {
                user: 9,
                cause: LeaveCause::Banned,
            }),
            event(StateEvent::UserServerMuted {
                user: 9,
                muted: true,
            }),
            ServerMsg::Bans {
                before: 0,
                bans: vec![ban(3), ban(2)],
            },
            ServerMsg::Audit {
                before: 9,
                entries: AuditAction::ALL.map(audit_entry).to_vec(),
            },
            event(StateEvent::ChannelCreated(channel(5, "Новый"))),
            event(StateEvent::ChannelChanged(channel(5, "Другой"))),
            event(StateEvent::ChannelMoved { channel: 5, to: 0 }),
            event(StateEvent::ChannelDeleted { channel: 5 }),
            event(StateEvent::RolesChanged(Roles::default())),
            event(StateEvent::UserRole {
                user: 9,
                role: RoleId::OWNER,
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
                counter: 9,
                body: vec![1, 2, 3],
                key: [8; 48],
            },
            ServerMsg::VoiceKey {
                from: 4,
                counter: u64::MAX,
                id: 2,
                key: [6; 48],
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
            ErrorCode::UnknownUser,
            ErrorCode::ChannelFull,
            ErrorCode::WrongPassword,
            ErrorCode::LastOpenChannel,
            ErrorCode::UnknownRole,
            ErrorCode::TooManyRoles,
            ErrorCode::DefaultRole,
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
    fn the_largest_messages_fit_a_frame() {
        let channel = |id| channel(id, &"😀".repeat(MAX_CHANNEL_NAME_CHARS));
        let role = Role {
            id: RoleId(9),
            settings: RoleSettings {
                name: "😀".repeat(MAX_ROLE_NAME_CHARS),
                ..RoleSettings::default()
            },
        };
        let msg = ServerMsg::Welcome {
            version: CONTROL_VERSION,
            user_id: 1,
            server_name: "😀".repeat(MAX_SERVER_NAME_CHARS),
            snapshot: Snapshot {
                revision: 1,
                locked: false,
                roles: Roles {
                    list: vec![role.clone(); MAX_ROLES],
                    default: role.id,
                },
                channels: (0..MAX_CHANNELS as u32).map(channel).collect(),
                users: (0..200)
                    .map(|id| user(id, &"😀".repeat(MAX_NICKNAME_CHARS)))
                    .collect(),
            },
        };
        msg.encode_frame(&mut Vec::new()); // panics if too large
        ServerMsg::Bans {
            before: 0,
            bans: vec![ban(1); PAGE_SIZE],
        }
        .encode_frame(&mut Vec::new());
        ServerMsg::Audit {
            before: 0,
            entries: vec![audit_entry(AuditAction::Banned); PAGE_SIZE],
        }
        .encode_frame(&mut Vec::new());
    }

    #[test]
    fn debug_does_not_print_the_owner_token() {
        let r = Request::ClaimOwner {
            token: OwnerToken("s3cret".into()),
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
            ServerMsg::decode(&[0x8B, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 3, 0xFF, 0xFF]),
            Err(ControlError::Truncated)
        );
        // Unknown error code in a reply.
        assert_eq!(
            ServerMsg::decode(&[0x8A, 0, 0, 0, 1, 0xEE]),
            Err(ControlError::InvalidValue)
        );
        // A permission without a meaning.
        assert_eq!(
            ClientMsg::decode(&[0x17, 0, 0, 0, 1, 0, 1, b'a', 0, 0xFF, 0xFF]),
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
            card: card(1),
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
