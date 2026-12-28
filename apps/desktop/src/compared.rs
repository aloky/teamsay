//! Whom the user has compared safety codes with (`%APPDATA%\\TeamSay\\compared`, ADR-0031).
//!
//! One `KEY NICKNAME` line per person, the key in hex. A key belongs to a person on every
//! server. Not secret, but whoever can write here can lie to the user, as with the rest of
//! the settings.

use std::collections::BTreeMap;
use std::path::PathBuf;

use teamsay_protocol::control::PublicKey;

#[derive(Debug, Default, PartialEq)]
pub struct Compared {
    people: BTreeMap<PublicKey, String>,
}

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::config::dir()?.join("compared"))
}

impl Compared {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Self::default, |s| Self::parse(&s))
    }

    pub fn has(&self, key: &PublicKey) -> bool {
        self.people.contains_key(key)
    }

    /// Somebody compared has this name, but nobody of that name has this key.
    pub fn is_imitated(&self, key: &PublicKey, nickname: &str) -> bool {
        let name = nickname.to_lowercase();
        !self.has(key) && self.people.values().any(|n| n.to_lowercase() == name)
    }

    /// Remembers the person or forgets them, and saves the file.
    pub fn set(&mut self, key: PublicKey, nickname: &str, same: bool) -> std::io::Result<()> {
        if same {
            self.people.insert(key, nickname.to_owned());
        } else {
            self.people.remove(&key);
        }
        match path() {
            Some(p) => crate::config::write_atomic(&p, &self.render()),
            None => Ok(()),
        }
    }

    fn parse(text: &str) -> Self {
        let person = |l: &str| {
            let (key, name) = l.split_once(' ')?;
            // The same form as a fingerprint: 32 bytes in hex.
            let key: teamsay_transport::Fingerprint = key.parse().ok()?;
            Some((*key.as_bytes(), name.to_owned()))
        };
        Self {
            people: text.lines().filter_map(person).collect(),
        }
    }

    fn render(&self) -> String {
        let hex = |key: &PublicKey| key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let people = self.people.iter();
        people.map(|(k, n)| format!("{} {n}\n", hex(k))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_remembered_by_key_and_missed_by_name() {
        let mut c = Compared::default();
        c.set([1; 32], "Тим Б", true).unwrap();
        assert!(c.has(&[1; 32]) && !c.has(&[2; 32]));
        assert!(c.is_imitated(&[2; 32], "тим б"));
        assert!(!c.is_imitated(&[1; 32], "Тим Б") && !c.is_imitated(&[2; 32], "Лиза"));
        assert_eq!(Compared::parse(&(c.render() + "junk\nab cd\n")), c);
        c.set([1; 32], "", false).unwrap();
        assert_eq!(c, Compared::default());
    }
}
