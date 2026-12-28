//! The keys of one connection (ADR-0031): what is said and written leaves this client
//! encrypted for the people it knows to be there, and the server has no key. No I/O here.
//!
//! Everybody encrypts their voice with a key of their own and gives it to each person in
//! the channel. When somebody comes or goes there is a new one, so that nobody hears what
//! was said before or after they were there.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use teamsay_protocol::control::{
    ChatTarget, ClientMsg, PublicKey, Request, SealCard, StateEvent, User, WrappedKey,
    validate_chat,
};
use teamsay_protocol::voice::ServerVoice;
use teamsay_transport::seal::{
    FrameHead, Peer, Purpose, Sealer, VoiceOpener, VoiceSealer, new_secret, open_text, seal_text,
    voice_key_id,
};

/// New keys are at least this far apart, however many come and go.
const APART: Duration = Duration::from_millis(500);
/// The same for the first key in another channel.
const APART_ON_ENTRY: Duration = Duration::from_millis(100);
/// Until a new key is used the others have time to get it: voice may be faster.
const SETTLE: Duration = Duration::from_millis(300);
/// A key is not used longer than this, even if nobody comes or goes.
const RENEW: Duration = Duration::from_secs(10 * 60);
/// Keys kept for each speaker: the one in use, the next one, and one for late frames.
const KEYS_KEPT: usize = 3;

struct Person {
    channel: u32,
    identity: PublicKey,
    card: SealCard,
    /// `None`: the card is not genuine. Nothing is sent to them, nothing taken from them.
    peer: Option<Peer>,
    /// The counter of the last key from them.
    last: u64,
    /// To their voice, oldest first.
    voices: Vec<(u32, VoiceOpener)>,
}

pub struct Vault {
    sealer: Sealer,
    me: u32,
    channel: Option<u32>,
    people: HashMap<u32, Person>,
    /// Of the last key wrapped.
    counter: u64,
    voice: Option<VoiceSealer>,
    /// To be used from then on.
    next: Option<(Instant, VoiceSealer)>,
    voice_id: u32,
    /// Who should have the key, with their session keys.
    wanted: BTreeMap<u32, [u8; 32]>,
    /// Who has the newest one.
    given: BTreeMap<u32, [u8; 32]>,
    made: Option<Instant>,
    entered: bool,
}

impl Vault {
    /// Of the user `me`, with everybody online.
    pub fn new(sealer: Sealer, me: u32, users: &[User]) -> Self {
        let mut vault = Self {
            sealer,
            me,
            channel: None,
            people: HashMap::new(),
            counter: 0,
            voice: None,
            next: None,
            voice_id: 0,
            wanted: BTreeMap::new(),
            given: BTreeMap::new(),
            made: None,
            entered: true,
        };
        vault.replace(users);
        vault
    }

    /// Everybody online as the server lists them now.
    pub fn replace(&mut self, users: &[User]) {
        self.people
            .retain(|id, _| users.iter().any(|u| u.id == *id));
        users.iter().for_each(|u| self.meet(u));
        self.count_listeners();
    }

    pub fn apply(&mut self, event: &StateEvent) {
        match event {
            StateEvent::UserJoined(u) => self.meet(u),
            StateEvent::UserLeft { user, .. } => {
                self.people.remove(user);
            }
            StateEvent::UserMoved { user, channel } => self.moved(*user, *channel),
            _ => return,
        }
        self.count_listeners();
    }

    /// Somebody new, or with another nickname.
    fn meet(&mut self, u: &User) {
        let known = self.people.get(&u.id);
        if !known.is_some_and(|p| (p.identity, p.card) == (u.identity, u.card)) {
            let person = Person {
                channel: u.channel,
                identity: u.identity,
                card: u.card,
                peer: self.sealer.peer(&u.identity, &u.card),
                last: 0,
                voices: Vec::new(),
            };
            self.people.insert(u.id, person);
        }
        self.moved(u.id, u.channel);
    }

    fn moved(&mut self, user: u32, channel: u32) {
        if let Some(p) = self.people.get_mut(&user)
            && p.channel != channel
        {
            p.channel = channel;
            p.voices.clear();
        }
        if user == self.me && self.channel != Some(channel) {
            self.channel = Some(channel);
            self.entered = true;
            // Those left behind have the old one.
            self.silence();
            self.people.values_mut().for_each(|p| p.voices.clear());
        }
    }

    fn silence(&mut self) {
        self.voice = None;
        self.next = None;
        self.given.clear();
    }

    /// Everybody else in the channel to whom the user can speak.
    fn listeners(&self) -> impl Iterator<Item = (u32, &Person, &Peer)> {
        self.people
            .iter()
            .filter(|(id, p)| **id != self.me && Some(p.channel) == self.channel)
            .filter_map(|(id, p)| Some((*id, p, p.peer.as_ref()?)))
    }

    fn count_listeners(&mut self) {
        let all = self.listeners().map(|(id, p, _)| (id, p.card.key));
        self.wanted = all.collect();
    }

    /// When a new key is to be made, seen from `now`.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        if self.wanted.is_empty() && self.given.is_empty() {
            return None;
        }
        let Some(made) = self.made else {
            return Some(now);
        };
        Some(if self.wanted == self.given {
            made + RENEW
        } else if self.entered {
            made + APART_ON_ENTRY
        } else {
            made + APART
        })
    }

    /// A new key for the voice if it is time for one, for the server to hand on.
    pub fn new_key(&mut self, now: Instant) -> Option<ClientMsg> {
        if self.due(now).is_none_or(|due| due > now) {
            return None;
        }
        if self.wanted.is_empty() {
            self.silence();
            return None;
        }
        // Without randomness there is no key: better silent than overheard.
        let Ok(secret) = new_secret() else {
            self.silence();
            self.made = Some(now);
            return None;
        };
        self.voice_id += 1;
        self.counter += 1;
        let (id, counter) = (self.voice_id, self.counter);
        let keys = self
            .listeners()
            .map(|(to, _, peer)| (to, peer.wrap(counter, &Purpose::Voice(id), &secret)))
            .collect();
        let sealer = VoiceSealer::new(id, &secret);
        self.use_next(now);
        if self.voice.is_none() {
            self.voice = Some(sealer);
        } else {
            self.next = Some((now + SETTLE, sealer));
        }
        self.given.clone_from(&self.wanted);
        self.made = Some(now);
        self.entered = false;
        Some(ClientMsg::VoiceKey { counter, id, keys })
    }

    fn use_next(&mut self, now: Instant) {
        if let Some((_, next)) = self.next.take_if(|(from, _)| *from <= now) {
            self.voice = Some(next);
        }
    }

    /// Encrypts a frame of the user's voice into `out`; `false` if nobody can hear it.
    pub fn seal(&mut self, head: FrameHead, frame: &[u8], out: &mut Vec<u8>) -> bool {
        self.use_next(Instant::now());
        let voice = self.voice.as_mut();
        voice.is_some_and(|v| v.seal(head, frame, out).is_some())
    }

    /// The key to the voice of `from`, if it is really from them.
    pub fn take(&mut self, from: u32, counter: u64, id: u32, key: &WrappedKey) {
        let channel = self.channel;
        let Some(p) = self.people.get_mut(&from) else {
            return;
        };
        if Some(p.channel) != channel || from == self.me {
            return;
        }
        if let Some(secret) = p.unwrap(counter, &Purpose::Voice(id), key) {
            if p.voices.len() == KEYS_KEPT {
                p.voices.remove(0);
            }
            p.voices.push((id, VoiceOpener::new(&secret)));
        }
    }

    /// The Opus frame in a datagram.
    pub fn open(&mut self, v: &ServerVoice<'_>) -> Option<Vec<u8>> {
        let id = voice_key_id(v.payload)?;
        let p = self.people.get_mut(&v.sender_id)?;
        let (_, opener) = p.voices.iter_mut().find(|(i, _)| *i == id)?;
        opener.open(v.into(), v.payload)
    }

    /// A message for everybody the target means who is here now.
    pub fn write(&mut self, target: ChatTarget, text: &str) -> Option<Request> {
        let secret = new_secret().ok()?;
        let body = seal_text(&secret, &validate_chat(text)?);
        self.counter += 1;
        let counter = self.counter;
        let purpose = Purpose::Chat(target, &body);
        let keys = self
            .people
            .iter()
            .filter(|(_, p)| target == ChatTarget::Server || Some(p.channel) == self.channel)
            .filter_map(|(to, p)| Some((*to, p.peer.as_ref()?.wrap(counter, &purpose, &secret))))
            .collect();
        Some(Request::Chat {
            target,
            counter,
            body,
            keys,
        })
    }

    /// The text of a message; `None` if it is not from `from`, changed or not new.
    pub fn read(
        &mut self,
        from: u32,
        target: ChatTarget,
        counter: u64,
        body: &[u8],
        key: &WrappedKey,
    ) -> Option<String> {
        let p = self.people.get_mut(&from)?;
        let secret = p.unwrap(counter, &Purpose::Chat(target, body), key)?;
        // The server could not check it.
        validate_chat(&open_text(&secret, body)?)
    }
}

impl Person {
    /// Every counter once, and only upwards: nothing old is taken for new.
    fn unwrap(
        &mut self,
        counter: u64,
        purpose: &Purpose<'_>,
        key: &WrappedKey,
    ) -> Option<[u8; 32]> {
        if counter <= self.last {
            return None;
        }
        let secret = self.peer.as_ref()?.unwrap(counter, purpose, key)?;
        self.last = counter;
        Some(secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamsay_protocol::control::LeaveCause;
    use teamsay_protocol::moderation::RoleId;
    use teamsay_transport::Fingerprint;
    use teamsay_transport::auth::ClientKey;

    const HEAD: FrameHead = FrameHead {
        epoch: 1,
        sequence: 1,
        timestamp: 0,
    };

    fn person(id: u32, server: &str) -> (Sealer, User) {
        let key = ClientKey::ephemeral().unwrap();
        let server: Fingerprint = server.repeat(32).parse().unwrap();
        let sealer = Sealer::new(&key, &server).unwrap();
        let user = User {
            id,
            nickname: format!("u{id}"),
            channel: 1,
            muted: false,
            deafened: false,
            server_muted: false,
            role: RoleId::MEMBER,
            identity: key.public_key(),
            card: sealer.card(),
        };
        (sealer, user)
    }

    /// Everybody in channel 1, and what the server knows of them.
    fn room(servers: &[&str]) -> (Vec<Vault>, Vec<User>) {
        let people = (1..).zip(servers).map(|(id, s)| person(id, s));
        let (sealers, users): (Vec<_>, Vec<_>) = people.unzip();
        let vaults = sealers.into_iter().zip(1..);
        let vaults = vaults.map(|(s, id)| Vault::new(s, id, &users)).collect();
        (vaults, users)
    }

    /// Makes the key of `from` and hands it on as the server does. Who got it.
    fn give(vaults: &mut [Vault], from: usize, now: Instant) -> Vec<u32> {
        let Some(ClientMsg::VoiceKey { counter, id, keys }) = vaults[from].new_key(now) else {
            return Vec::new();
        };
        let mut to: Vec<_> = keys.iter().map(|(to, _)| *to).collect();
        for (to, key) in keys {
            vaults[to as usize - 1].take(from as u32 + 1, counter, id, &key);
        }
        to.sort_unstable();
        to
    }

    fn say(vault: &mut Vault) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        vault.seal(HEAD, b"opus", &mut out).then_some(out)
    }

    fn hears(vault: &mut Vault, sender_id: u32, payload: &[u8]) -> bool {
        let v = ServerVoice {
            stream_epoch: HEAD.epoch,
            sender_id,
            sequence: HEAD.sequence,
            timestamp: HEAD.timestamp,
            payload,
        };
        vault.open(&v).is_some_and(|f| f == b"opus")
    }

    #[test]
    fn who_comes_later_or_has_left_has_no_key() {
        let start = Instant::now();
        let (mut v, users) = room(&["aa", "aa", "aa"]);
        let gone = |user| StateEvent::UserLeft {
            user,
            cause: LeaveCause::Left,
        };
        v[0].apply(&gone(3));
        assert_eq!(give(&mut v, 0, start), [2]);
        let before = say(&mut v[0]).unwrap();
        assert!(!hears(&mut v[2], 1, &before) && !hears(&mut v[1], 3, &before));
        assert!(hears(&mut v[1], 1, &before));
        assert!(!hears(&mut v[1], 1, &before), "played again");

        // 3 comes: a new key soon, in use only once everybody has had time to get it.
        v[0].apply(&StateEvent::UserJoined(users[2].clone()));
        assert_eq!(give(&mut v, 0, start), [0; 0]);
        assert_eq!(give(&mut v, 0, start + APART), [2, 3]);
        let between = say(&mut v[0]).unwrap();
        assert!(hears(&mut v[1], 1, &between) && !hears(&mut v[2], 1, &between));
        v[0].use_next(start + APART + SETTLE);
        let with_three = say(&mut v[0]).unwrap();
        assert!(hears(&mut v[1], 1, &with_three) && hears(&mut v[2], 1, &with_three));

        // 2 leaves; what is said then is not for them, even if the server lets them have it.
        v[0].apply(&gone(2));
        let later = start + APART * 2;
        assert_eq!(give(&mut v, 0, later), [3]);
        v[0].use_next(later + SETTLE);
        let after = say(&mut v[0]).unwrap();
        assert!(!hears(&mut v[1], 1, &after) && hears(&mut v[2], 1, &after));

        // Without a change only after a while.
        assert_eq!(v[0].due(later), Some(later + RENEW));
        // Alone there is nobody to talk to.
        v[0].apply(&gone(3));
        assert_eq!(give(&mut v, 0, later + APART), [0; 0]);
        assert!(say(&mut v[0]).is_none() && v[0].due(later).is_none());
    }

    #[test]
    fn another_channel_has_another_key_at_once() {
        let now = Instant::now();
        let (mut v, _) = room(&["aa", "aa", "aa"]);
        let moved = |user| StateEvent::UserMoved { user, channel: 2 };
        for vault in &mut v {
            vault.apply(&moved(3));
        }
        assert_eq!(give(&mut v, 0, now), [2]);
        for vault in &mut v {
            vault.apply(&moved(1));
        }
        assert!(say(&mut v[0]).is_none(), "the old key is known to 2");
        assert_eq!(give(&mut v, 0, now + APART_ON_ENTRY), [3]);
        let there = say(&mut v[0]).unwrap();
        assert!(hears(&mut v[2], 1, &there) && !hears(&mut v[1], 1, &there));
    }

    #[test]
    fn nothing_goes_to_somebody_whose_key_the_server_could_have_changed() {
        let (mut v, mut users) = room(&["aa", "aa", "bb"]);
        assert_eq!(give(&mut v, 0, Instant::now()), [2]);
        let Some(Request::Chat { keys, .. }) = v[0].write(ChatTarget::Server, "x") else {
            panic!("not written");
        };
        assert!(keys.iter().all(|(to, _)| *to != 3));
        // The server gives itself out as 2 with a key of its own.
        users[1].card.key = person(9, "aa").1.card.key;
        v[0].apply(&StateEvent::UserJoined(users[1].clone()));
        assert!(v[0].listeners().next().is_none());
    }

    #[test]
    fn messages_are_read_once_by_those_they_are_for() {
        let (mut v, _) = room(&["aa", "aa", "aa"]);
        let moved = StateEvent::UserMoved {
            user: 3,
            channel: 2,
        };
        v[0].apply(&moved);
        let target = ChatTarget::Channel;
        let Some(Request::Chat {
            counter,
            body,
            keys,
            ..
        }) = v[0].write(target, " привет ")
        else {
            panic!("not written");
        };
        let mut to: Vec<_> = keys.iter().map(|(to, _)| *to).collect();
        to.sort_unstable();
        assert_eq!(to, [1, 2], "the sender too, as a confirmation");
        for (to, key) in keys {
            let reader = &mut v[to as usize - 1];
            let mut other = body.clone();
            other[0] ^= 1;
            assert_eq!(reader.read(1, target, counter, &other, &key), None);
            assert_eq!(reader.read(2 + to % 2, target, counter, &body, &key), None);
            let text = reader.read(1, target, counter, &body, &key);
            assert_eq!(text.as_deref(), Some("привет"));
            assert_eq!(reader.read(1, target, counter, &body, &key), None, "again");
        }
        assert!(v[0].write(target, "a\u{1b}b").is_none());
    }
}
