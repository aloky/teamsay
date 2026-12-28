//! Remembered server certificates (`%APPDATA%\TeamSay\known_servers`), trust on
//! first use like SSH's `known_hosts` or TeamSpeak (PRD §10, ADR-0010).
//!
//! One `host:port FINGERPRINT` line per server. The first successful connection to
//! an address stores the certificate's fingerprint; later connections accept only
//! that certificate. Not secret, so a plain file next to `client.cfg`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use teamsay_transport::Fingerprint;

/// The server of the public lobbies: nobody can stand in for it, not even the first time.
/// If its certificate is changed on purpose, this has to be changed before.
const BUILT_IN: (&str, &str) = (
    "saypublic.novo.kg:7443",
    "53:4E:C5:1D:17:2F:C1:48:0F:FC:41:FC:3C:37:0D:85:3B:D9:02:19:B1:38:B1:83:28:18:4E:6B:BA:5B:DC:CA",
);

#[derive(Debug, Default, PartialEq)]
pub struct KnownServers {
    servers: BTreeMap<String, Fingerprint>,
}

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::config::dir()?.join("known_servers"))
}

impl KnownServers {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Self::default, |s| Self::parse(&s))
    }

    /// `key` as made by `teamsay_session::link::certificate_key`.
    pub fn get(&self, key: &str) -> Option<Fingerprint> {
        let built_in = || (key == BUILT_IN.0).then(|| BUILT_IN.1.parse().ok())?;
        self.servers.get(key).copied().or_else(built_in)
    }

    /// Remembers (or replaces) a server's fingerprint and saves the file.
    pub fn remember(&mut self, key: &str, fp: Fingerprint) -> std::io::Result<()> {
        self.servers.insert(key.to_owned(), fp);
        match path() {
            Some(p) => crate::config::write_atomic(&p, &self.render()),
            None => Ok(()),
        }
    }

    fn parse(text: &str) -> Self {
        let servers = text
            .lines()
            .filter_map(|l| {
                let (key, fp) = l.trim().split_once(' ')?;
                Some((key.to_owned(), fp.trim().parse().ok()?))
            })
            .collect();
        Self { servers }
    }

    fn render(&self) -> String {
        self.servers
            .iter()
            .map(|(k, fp)| format!("{k} {fp}\n"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_skips_bad_lines() {
        let fp: Fingerprint = "09:F0:20:07:8D:36:85:A4:55:E2:06:E1:7D:50:4A:E2:\
                               9D:E3:DF:7B:8C:04:7D:A1:1B:8C:2F:B6:B8:82:F1:F0"
            .parse()
            .unwrap();
        let mut k = KnownServers::default();
        k.servers.insert("example.org:7443".into(), fp);
        k.servers.insert("[::1]:7443".into(), fp);
        let text = k.render();
        assert_eq!(KnownServers::parse(&text), k);
        let messy = format!("{text}garbage\nhost:1 not-a-fingerprint\n\n");
        assert_eq!(KnownServers::parse(&messy), k);
        assert_eq!(k.get("example.org:7443"), Some(fp));
        assert_eq!(k.get("example.org:7444"), None);
    }

    #[test]
    fn the_public_server_is_known_from_the_start() {
        let mut k = KnownServers::default();
        assert!(k.get(BUILT_IN.0).is_some());
        let other: Fingerprint = "ab".repeat(32).parse().unwrap();
        k.remember(BUILT_IN.0, other).unwrap();
        assert_eq!(k.get(BUILT_IN.0), Some(other), "trusted by hand");
    }
}
