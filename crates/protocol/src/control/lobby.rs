//! Lobbies: servers of their own that live in the memory of one program and disappear when
//! everybody has left (ADR-0030).
//!
//! A lobby has a short id. A client asks for it in the TLS handshake, as the name of the server
//! ([`server_name`]); from then on the lobby is a server like any other. A connection without
//! such a name is for questions: each has a bidirectional stream, one frame there, one back; for
//! the list one more whenever it changes, as long as the stream is open.
//! Whatever follows the known fields is ignored, for later ones.

use super::{ControlError, PublicKey, Reader, Writer, frame, len_u16};
use crate::channel::Password;

/// No vowels and nothing that looks like something else, to be read out and not to make words.
pub const ID_LETTERS: &[u8] = b"bcdfghjkmnpqrstvwxz";
pub const ID_DIGITS: &[u8] = b"23456789";
/// Longer than a group of an IPv6 address, longer than a port.
pub const ID_LEN: usize = 6;
pub const MAX_LOBBY_NAME_CHARS: usize = 40;
/// Lobbies in one [`Listing`]. Keeps it within one control frame.
pub const MAX_LISTED: usize = 200;

const NAME_SUFFIX: &str = ".lobby.teamsay";

/// The id as it is meant: capital letters are the same.
pub fn parse_id(s: &str) -> Option<String> {
    let id = s.to_ascii_lowercase();
    let mut chars = id.bytes();
    let first = chars.next()?;
    let fits = id.len() == ID_LEN
        && ID_LETTERS.contains(&first)
        && chars.all(|c| ID_LETTERS.contains(&c) || ID_DIGITS.contains(&c));
    fits.then_some(id)
}

/// `teamsay.global:k7f3q2` or `example.org:7443:k7f3q2` in two: the address of the server and
/// the id of the lobby, if there is one.
pub fn split_address(address: &str) -> (&str, Option<String>) {
    let address = address.trim();
    match address.rsplit_once(':') {
        Some((server, id)) if !server.is_empty() => match parse_id(id) {
            Some(id) => (server, Some(id)),
            None => (address, None),
        },
        _ => (address, None),
    }
}

/// What the client calls the server in the TLS handshake to get into a lobby.
pub fn server_name(id: &str) -> String {
    format!("{id}{NAME_SUFFIX}")
}

/// The lobby meant by a name from the handshake.
pub fn from_server_name(name: &str) -> Option<String> {
    parse_id(name.strip_suffix(NAME_SUFFIX)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyAsk {
    /// The answer is a [`Listing`], and another one after every change until the stream ends.
    List,
    /// The answer is [`Created`].
    Create(NewLobby),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLobby {
    pub name: String,
    /// Empty: none.
    pub password: Password,
    /// Everybody sees it in the list; otherwise one has to know its id.
    pub listed: bool,
    /// Who becomes the owner. Needs no proof: only who has the key can come in with it.
    pub owner: PublicKey,
}

/// A lobby as everybody sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lobby {
    pub id: String,
    pub name: String,
    pub people: u16,
    pub limit: u16,
    /// Has a password.
    pub locked: bool,
}

/// The newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing(pub Vec<Lobby>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    /// The id.
    Done(String),
    /// Name or password not allowed.
    Invalid,
    /// Too many from this address lately.
    TooMany,
    /// No room for another one, or the server failed.
    Full,
}

impl LobbyAsk {
    // Far from the tags of `ClientMsg`: who takes this for a usual server says `Hello`.
    const LIST: u8 = 0x51;
    const CREATE: u8 = 0x52;

    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w: &mut Writer<'_>| match self {
            Self::List => w.u8(Self::LIST),
            Self::Create(new) => {
                w.u8(Self::CREATE);
                w.str(&new.name);
                w.str(&new.password.0);
                w.bool(new.listed);
                w.bytes(&new.owner);
            }
        });
    }

    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        match r.u8()? {
            Self::LIST => Ok(Self::List),
            Self::CREATE => Ok(Self::Create(NewLobby {
                name: r.str()?,
                password: Password(r.str()?),
                listed: r.bool()?,
                owner: r.array()?,
            })),
            t => Err(ControlError::UnknownTag(t)),
        }
    }
}

impl Listing {
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        let all = &self.0[..self.0.len().min(MAX_LISTED)];
        frame(out, |w: &mut Writer<'_>| {
            w.u16(len_u16(all.len()));
            for l in all {
                w.str(&l.id);
                w.str(&l.name);
                w.u16(l.people);
                w.u16(l.limit);
                w.bool(l.locked);
            }
        });
    }

    /// Names and ids are checked: the list is shown to everybody.
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        let mut all = Vec::new();
        for _ in 0..r.u16()? {
            let id = parse_id(&r.str()?);
            let name = super::validate_name(&r.str()?, MAX_LOBBY_NAME_CHARS);
            let (people, limit, locked) = (r.u16()?, r.u16()?, r.bool()?);
            if let (Some(id), Some(name)) = (id, name) {
                all.push(Lobby {
                    id,
                    name,
                    people,
                    limit,
                    locked,
                });
            }
        }
        Ok(Self(all))
    }
}

impl Created {
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w: &mut Writer<'_>| match self {
            Self::Done(id) => {
                w.u8(0);
                w.str(id);
            }
            Self::Invalid => w.u8(1),
            Self::TooMany => w.u8(2),
            Self::Full => w.u8(3),
        });
    }

    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        Ok(match r.u8()? {
            0 => Self::Done(parse_id(&r.str()?).ok_or(ControlError::InvalidValue)?),
            1 => Self::Invalid,
            2 => Self::TooMany,
            // Also what later versions may add.
            _ => Self::Full,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_told_from_a_port_and_an_ipv6_address() {
        let id = |s: &str| Some(s.to_owned());
        for (address, want) in [
            ("teamsay.global:k7f3q2", ("teamsay.global", id("k7f3q2"))),
            (" Teamsay.Global:K7F3Q2 ", ("Teamsay.Global", id("k7f3q2"))),
            (
                "example.org:7443:k7f3q2",
                ("example.org:7443", id("k7f3q2")),
            ),
            ("[::1]:7443:k7f3q2", ("[::1]:7443", id("k7f3q2"))),
            ("example.org", ("example.org", None)),
            ("example.org:7443", ("example.org:7443", None)),
            ("example.org:234567", ("example.org:234567", None)),
            ("fd00::bcdf", ("fd00::bcdf", None)),
            ("::1", ("::1", None)),
            (":k7f3q2", (":k7f3q2", None)),
            // A vowel, too long.
            ("example.org:k7a3q2", ("example.org:k7a3q2", None)),
            ("example.org:k7f3q22", ("example.org:k7f3q22", None)),
        ] {
            assert_eq!(split_address(address), want);
        }
        assert_eq!(from_server_name(&server_name("k7f3q2")), id("k7f3q2"));
        assert_eq!(from_server_name("k7f3q2.example.org"), None);
        assert_eq!(from_server_name("localhost"), None);
    }

    #[test]
    fn messages_round_trip_and_leave_room_for_more() {
        let new = NewLobby {
            name: "Ночной рейд".into(),
            password: Password("тайна".into()),
            listed: true,
            owner: [7; 32],
        };
        for ask in [LobbyAsk::List, LobbyAsk::Create(new)] {
            let mut out = Vec::new();
            ask.encode_frame(&mut out);
            out.push(9);
            assert_eq!(LobbyAsk::decode(&out[4..]), Ok(ask));
        }
        assert!(LobbyAsk::decode(&[super::super::tag::HELLO]).is_err());
        for answer in [
            Created::Done("k7f3q2".into()),
            Created::Invalid,
            Created::TooMany,
            Created::Full,
        ] {
            let mut out = Vec::new();
            answer.encode_frame(&mut out);
            assert_eq!(Created::decode(&out[4..]), Ok(answer));
        }
        assert!(Created::decode(&[0, 0, 1, b'k']).is_err());
    }

    #[test]
    fn the_longest_list_fits_and_odd_names_are_left_out() {
        let lobby = |name: String| Lobby {
            id: "k7f3q2".into(),
            name,
            people: 3,
            limit: 50,
            locked: true,
        };
        let long = lobby("😀".repeat(MAX_LOBBY_NAME_CHARS));
        let mut out = Vec::new();
        Listing(vec![long.clone(); MAX_LISTED + 5]).encode_frame(&mut out);
        assert!(out.len() < crate::MAX_CONTROL_FRAME_SIZE);
        let read = Listing::decode(&out[4..]).unwrap();
        assert_eq!(read.0, vec![long; MAX_LISTED]);

        out.clear();
        let all = vec![lobby("a\nb".into()), lobby("fine".into())];
        Listing(all).encode_frame(&mut out);
        assert_eq!(
            Listing::decode(&out[4..]),
            Ok(Listing(vec![lobby("fine".into())]))
        );
        assert!(Listing::decode(&[0xFF, 0xFF]).is_err());
    }
}
