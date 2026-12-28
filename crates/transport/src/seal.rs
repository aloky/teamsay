//! End-to-end encryption between clients (ADR-0031). The server passes on what is made here
//! and has no key to it.
//!
//! - A [`Sealer`] is the user's side of one connection: a new X25519 key, signed with the
//!   identity key together with the certificate of the server.
//! - A [`Peer`] is a pair of keys with another user, one for each direction. It wraps the
//!   keys of voice and of chat messages.
//! - [`VoiceSealer`] and [`VoiceOpener`] encrypt the frames of one speaker.
//!
//! Everything is from aws-lc-rs: X25519, HKDF-SHA-256, AES-256-GCM, Ed25519.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{PrivateKey, UnparsedPublicKey, X25519, agree};
use aws_lc_rs::digest::{SHA512, digest};
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use teamsay_protocol::control::{ChatTarget, PublicKey, SealCard, WrappedKey};
use teamsay_protocol::voice::{SEAL_OVERHEAD, ServerVoice};

use crate::auth::{ClientKey, is_signed_by, nonce, sha256};
use crate::{Fingerprint, TransportError};

const CARD_DOMAIN: &[u8] = b"teamsay/1 seal-card\0";
const PAIR_DOMAIN: &[u8] = b"teamsay/1 pair\0";
const CODE_DOMAIN: &[u8] = b"teamsay/1 safety-code\0";
const VOICE_DOMAIN: &[u8] = b"teamsay/1 voice-key\0";
const CHAT_DOMAIN: &[u8] = b"teamsay/1 chat-key\0";
const TAG_LEN: usize = 16;

/// A key for AES-256-GCM.
pub type Secret = [u8; 32];

pub fn new_secret() -> Result<Secret, TransportError> {
    nonce()
}

fn failed(what: &str) -> TransportError {
    TransportError::Key(format!("cannot make {what}"))
}

fn aes(secret: &Secret) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, secret).expect("AES-256 keys are 32 bytes"))
}

/// Never twice for one key: every counter is used once.
fn count(counter: u64) -> Nonce {
    let mut n = [0; 12];
    n[4..].copy_from_slice(&counter.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

fn card_message(server: &Fingerprint, key: &[u8; 32]) -> Vec<u8> {
    [CARD_DOMAIN, server.as_bytes(), key].concat()
}

/// Whether the card is from who has `identity`, and made for the server with this
/// certificate. It does not say who that is: a dishonest server can invent people with keys
/// of their own. That is what [`safety_code`] is for.
pub fn is_genuine(server: &Fingerprint, identity: &PublicKey, card: &SealCard) -> bool {
    is_signed_by(identity, &card_message(server, &card.key), &card.signature)
}

/// The user's side of one connection.
pub struct Sealer {
    private: PrivateKey,
    card: SealCard,
    identity: PublicKey,
    server: Fingerprint,
}

impl Sealer {
    pub fn new(key: &ClientKey, server: &Fingerprint) -> Result<Self, TransportError> {
        let private = PrivateKey::generate(&X25519).map_err(|_| failed("a session key"))?;
        let public = private
            .compute_public_key()
            .map_err(|_| failed("a session key"))?;
        let public = public
            .as_ref()
            .try_into()
            .expect("X25519 public keys are 32 bytes");
        Ok(Self {
            private,
            card: SealCard {
                key: public,
                signature: key.sign(&card_message(server, &public)),
            },
            identity: key.public_key(),
            server: *server,
        })
    }

    pub fn card(&self) -> SealCard {
        self.card
    }

    /// `None` if the card is not genuine.
    pub fn peer(&self, identity: &PublicKey, card: &SealCard) -> Option<Peer> {
        if !is_genuine(&self.server, identity, card) {
            return None;
        }
        let theirs = UnparsedPublicKey::new(&X25519, card.key);
        // Fails for keys that would lead to a known secret.
        agree(&self.private, theirs, (), |shared| {
            let prk = Salt::new(HKDF_SHA256, self.server.as_bytes()).extract(shared);
            let (me, them) = (
                [self.identity, self.card.key].concat(),
                [*identity, card.key].concat(),
            );
            let key = |from: &[u8], to: &[u8]| -> Result<LessSafeKey, ()> {
                let mut out = Secret::default();
                prk.expand(&[PAIR_DOMAIN, from, to], HKDF_SHA256)
                    .and_then(|okm| okm.fill(&mut out))
                    .map_err(|_| ())?;
                Ok(aes(&out))
            };
            Ok(Peer {
                to: key(&me, &them)?,
                from: key(&them, &me)?,
            })
        })
        .ok()
    }
}

/// What a wrapped key is for. It opens only with the same.
pub enum Purpose<'a> {
    /// The id of the key.
    Voice(u32),
    /// The encrypted text: nobody else who got its key can put another one in its place.
    Chat(ChatTarget, &'a [u8]),
}

impl Purpose<'_> {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Voice(id) => [VOICE_DOMAIN, &id.to_be_bytes()].concat(),
            Self::Chat(target, body) => {
                let target = match target {
                    ChatTarget::Server => 0,
                    ChatTarget::Channel => 1,
                };
                [CHAT_DOMAIN, &[target], &sha256(body)].concat()
            }
        }
    }
}

/// The keys shared with one other user, or with oneself.
pub struct Peer {
    to: LessSafeKey,
    from: LessSafeKey,
}

impl Peer {
    /// `counter` must not be used again on the same [`Sealer`].
    pub fn wrap(&self, counter: u64, purpose: &Purpose<'_>, secret: &Secret) -> WrappedKey {
        let mut out = [0; 48];
        let (body, tag) = out.split_at_mut(secret.len());
        body.copy_from_slice(secret);
        let aad = Aad::from(purpose.bytes());
        let made = self
            .to
            .seal_in_place_separate_tag(count(counter), aad, body)
            .expect("32 bytes can be sealed");
        tag.copy_from_slice(made.as_ref());
        out
    }

    /// The caller has to refuse counters that are not higher than the last one.
    pub fn unwrap(&self, counter: u64, purpose: &Purpose<'_>, key: &WrappedKey) -> Option<Secret> {
        let mut buf = *key;
        let aad = Aad::from(purpose.bytes());
        let secret = self
            .from
            .open_in_place(count(counter), aad, &mut buf)
            .ok()?;
        (*secret).try_into().ok()
    }
}

/// Encrypts a chat message with a key of its own.
pub fn seal_text(secret: &Secret, text: &str) -> Vec<u8> {
    let mut out = text.as_bytes().to_vec();
    aes(secret)
        .seal_in_place_append_tag(count(0), Aad::empty(), &mut out)
        .expect("short texts can be sealed");
    out
}

pub fn open_text(secret: &Secret, body: &[u8]) -> Option<String> {
    let mut buf = body.to_vec();
    let text = aes(secret)
        .open_in_place(count(0), Aad::empty(), &mut buf)
        .ok()?;
    String::from_utf8(text.to_vec()).ok()
}

/// The numbers of a frame that travel in the open.
#[derive(Debug, Clone, Copy)]
pub struct FrameHead {
    pub epoch: u16,
    pub sequence: u32,
    pub timestamp: u32,
}

impl FrameHead {
    fn aad(self) -> Aad<[u8; 10]> {
        let mut out = [0; 10];
        out[..2].copy_from_slice(&self.epoch.to_be_bytes());
        out[2..6].copy_from_slice(&self.sequence.to_be_bytes());
        out[6..].copy_from_slice(&self.timestamp.to_be_bytes());
        Aad::from(out)
    }
}

impl From<&ServerVoice<'_>> for FrameHead {
    fn from(v: &ServerVoice<'_>) -> Self {
        Self {
            epoch: v.stream_epoch,
            sequence: v.sequence,
            timestamp: v.timestamp,
        }
    }
}

/// Encrypts the user's voice with one key.
pub struct VoiceSealer {
    id: u32,
    key: LessSafeKey,
    counter: u32,
}

impl VoiceSealer {
    pub fn new(id: u32, secret: &Secret) -> Self {
        Self {
            id,
            key: aes(secret),
            counter: 0,
        }
    }

    /// Replaces what is in `out`. `None` after 2³² frames, which takes years.
    pub fn seal(&mut self, head: FrameHead, frame: &[u8], out: &mut Vec<u8>) -> Option<()> {
        self.counter = self.counter.checked_add(1)?;
        out.clear();
        out.extend_from_slice(&self.id.to_be_bytes());
        out.extend_from_slice(&self.counter.to_be_bytes());
        out.extend_from_slice(frame);
        let nonce = count(self.counter.into());
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce, head.aad(), &mut out[8..])
            .ok()?;
        out.extend_from_slice(tag.as_ref());
        Some(())
    }
}

/// The key a frame was sealed with.
pub fn voice_key_id(payload: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(*payload.first_chunk()?))
}

/// Decrypts the voice of somebody else with one key.
pub struct VoiceOpener {
    key: LessSafeKey,
    /// The highest counter so far, and which of the 128 up to it were there.
    last: u32,
    seen: u128,
}

impl VoiceOpener {
    pub fn new(secret: &Secret) -> Self {
        Self {
            key: aes(secret),
            last: 0,
            seen: 1,
        }
    }

    /// `None`: not from the speaker, changed on the way, or not for the first time.
    pub fn open(&mut self, head: FrameHead, payload: &[u8]) -> Option<Vec<u8>> {
        if payload.len() <= SEAL_OVERHEAD {
            return None;
        }
        let counter = u32::from_be_bytes(payload[4..8].try_into().ok()?);
        let behind = self.last.saturating_sub(counter);
        if behind >= u128::BITS || (counter <= self.last && self.seen >> behind & 1 == 1) {
            return None;
        }
        let mut frame = payload[8..].to_vec();
        self.key
            .open_in_place(count(counter.into()), head.aad(), &mut frame)
            .ok()?;
        frame.truncate(frame.len() - TAG_LEN);
        // Only now: a forged packet must not move the window.
        if counter > self.last {
            let ahead = counter - self.last;
            self.seen = self.seen.checked_shl(ahead).unwrap_or(0) | 1;
            self.last = counter;
        } else {
            self.seen |= 1 << behind;
        }
        Some(frame)
    }
}

/// Twelve groups of five digits, the same for both. If two people see the same ones, nobody
/// is between them.
pub fn safety_code(a: &PublicKey, b: &PublicKey) -> Vec<String> {
    let (first, second) = (a.min(b), a.max(b));
    let hash = digest(&SHA512, &[CODE_DOMAIN, first, second].concat());
    let groups = hash.as_ref().as_chunks::<5>().0.iter().take(12);
    groups
        .map(|g| {
            let n = g.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
            format!("{:05}", n % 100_000)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(n: u8) -> Fingerprint {
        format!("{n:02x}").repeat(32).parse().unwrap()
    }

    struct Person {
        key: ClientKey,
        sealer: Sealer,
    }

    fn person(on: u8) -> Person {
        let key = ClientKey::ephemeral().unwrap();
        let sealer = Sealer::new(&key, &server(on)).unwrap();
        Person { key, sealer }
    }

    impl Person {
        fn sees(&self, other: &Self) -> Option<Peer> {
            let id = other.key.public_key();
            self.sealer.peer(&id, &other.sealer.card())
        }
    }

    const HEAD: FrameHead = FrameHead {
        epoch: 1,
        sequence: 2,
        timestamp: 3,
    };

    #[test]
    fn only_the_receiver_unwraps_a_key() {
        let (a, b, c) = (person(1), person(1), person(1));
        let secret = new_secret().unwrap();
        let voice = Purpose::Voice(5);
        let to_b = a.sees(&b).unwrap().wrap(7, &voice, &secret);
        let from_a = b.sees(&a).unwrap();
        assert_eq!(from_a.unwrap(7, &voice, &to_b), Some(secret));
        // Another counter, id, purpose, receiver or sender, or sent back to who made it.
        assert_eq!(from_a.unwrap(8, &voice, &to_b), None);
        assert_eq!(from_a.unwrap(7, &Purpose::Voice(6), &to_b), None);
        let chat = Purpose::Chat(ChatTarget::Server, b"");
        assert_eq!(from_a.unwrap(7, &chat, &to_b), None);
        assert_eq!(c.sees(&a).unwrap().unwrap(7, &voice, &to_b), None);
        assert_eq!(b.sees(&c).unwrap().unwrap(7, &voice, &to_b), None);
        assert_eq!(a.sees(&b).unwrap().unwrap(7, &voice, &to_b), None);
        // One's own messages come back.
        let me = a.sees(&a).unwrap();
        assert_eq!(
            me.unwrap(1, &voice, &me.wrap(1, &voice, &secret)),
            Some(secret)
        );
    }

    #[test]
    fn a_card_of_somebody_else_or_for_another_server_is_refused() {
        let (a, b, elsewhere) = (person(1), person(1), person(2));
        assert!(a.sees(&elsewhere).is_none(), "somebody is in between");
        // The server puts a key of its own under the name of b.
        let mut card = b.sealer.card();
        card.key = person(1).sealer.card().key;
        assert!(a.sealer.peer(&b.key.public_key(), &card).is_none());
        // b signs a key with a known secret.
        let key = [0; 32];
        let signature = b.key.sign(&card_message(&server(1), &key));
        let card = SealCard { key, signature };
        assert!(is_genuine(&server(1), &b.key.public_key(), &card));
        assert!(a.sealer.peer(&b.key.public_key(), &card).is_none());
    }

    #[test]
    fn texts_open_only_with_their_key_and_unchanged() {
        let secret = new_secret().unwrap();
        let mut body = seal_text(&secret, "привет");
        assert!(
            !body
                .windows(4)
                .any(|w| "привет".as_bytes().windows(4).any(|t| t == w))
        );
        assert_eq!(open_text(&secret, &body).as_deref(), Some("привет"));
        assert_eq!(open_text(&new_secret().unwrap(), &body), None);
        body[0] ^= 1;
        assert_eq!(open_text(&secret, &body), None);
        assert_eq!(open_text(&secret, &[]), None);
    }

    #[test]
    fn voice_opens_once_in_any_order_and_unchanged() {
        let secret = new_secret().unwrap();
        let mut sealer = VoiceSealer::new(9, &secret);
        let mut opener = VoiceOpener::new(&secret);
        let mut packets: Vec<Vec<u8>> = (0..200)
            .map(|n| {
                let mut out = Vec::new();
                sealer.seal(HEAD, &[n; 80], &mut out).unwrap();
                assert_eq!(out.len(), 80 + SEAL_OVERHEAD);
                assert_eq!(voice_key_id(&out), Some(9));
                out
            })
            .collect();
        packets.swap(1, 3);
        let mut changed = packets[0].clone();
        changed[20] ^= 1;
        assert_eq!(opener.open(HEAD, &changed), None);
        let other = FrameHead {
            sequence: 9,
            ..HEAD
        };
        assert_eq!(opener.open(other, &packets[0]), None);
        for p in &packets[..199] {
            assert!(opener.open(HEAD, p).is_some());
            assert_eq!(opener.open(HEAD, p), None, "for the second time");
        }
        assert_eq!(opener.open(HEAD, &packets[0]), None, "long ago");
        assert_eq!(opener.open(HEAD, &packets[199]), Some(vec![199; 80]));
        let mut late = VoiceOpener::new(&secret);
        assert!(late.open(HEAD, &packets[199]).is_some());
        assert_eq!(late.open(HEAD, &packets[0]), None, "too late");
        assert!(late.open(HEAD, &packets[150]).is_some());
        for short in 0..=SEAL_OVERHEAD {
            assert_eq!(late.open(HEAD, &packets[5][..short]), None);
        }
    }

    #[test]
    fn both_see_the_same_safety_code() {
        let [a, b, c] = [(); 3].map(|()| ClientKey::ephemeral().unwrap().public_key());
        let code = safety_code(&a, &b);
        assert_eq!(code, safety_code(&b, &a));
        assert_ne!(code, safety_code(&a, &c));
        assert_eq!(code.len(), 12);
        assert!(code.iter().all(|g| g.len() == 5));
    }
}
