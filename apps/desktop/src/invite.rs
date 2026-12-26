//! Invite links: `https://teamsay.novo.kg/join#example.org:7443/<fingerprint>`.
//!
//! The page of the site opens the same thing as `teamsay://join/…`, or offers the download.
//! What stands after `#` never leaves the browser, so the site does not learn the server.
//! The fingerprint lets the first connection check the certificate (ADR-0010).

use teamsay_transport::Fingerprint;

const PAGE: &str = "https://teamsay.novo.kg/join#";
/// Registered with the system, see `platform::register_links`.
pub const SCHEME: &str = "teamsay:";

#[derive(Debug, Clone, PartialEq)]
pub struct Invite {
    pub address: String,
    pub fingerprint: Option<Fingerprint>,
}

impl Invite {
    pub fn link(&self) -> String {
        let mut link = format!("{PAGE}{}", self.address.trim());
        if let Some(f) = self.fingerprint {
            link += "/";
            link += &f.to_string().replace(':', "").to_lowercase();
        }
        link
    }

    /// Reads both kinds of links. They come from strangers: anything odd is refused.
    pub fn parse(link: &str) -> Option<Self> {
        let link = link.trim();
        let rest = link
            .strip_prefix(PAGE)
            .or_else(|| link.strip_prefix("teamsay://join/"))?;
        let rest = rest.replace("%5B", "[").replace("%5D", "]");
        let (address, fingerprint) = match rest.trim_end_matches('/').split_once('/') {
            Some((a, f)) => (a.to_owned(), Some(f.parse().ok()?)),
            None => (rest.trim_end_matches('/').to_owned(), None),
        };
        let fits = |c: char| c.is_alphanumeric() || ".-_:[]".contains(c);
        if address.is_empty() || address.chars().count() > 260 || !address.chars().all(fits) {
            return None;
        }
        Some(Self {
            address,
            fingerprint,
        })
    }

    /// The address means nothing outside the inviter's own network.
    pub fn is_local(&self) -> bool {
        let key = teamsay_session::link::certificate_key(&self.address);
        let host = key.rsplit_once(':').map_or("", |(h, _)| h);
        match host.trim_matches(['[', ']']).parse() {
            Ok(std::net::IpAddr::V4(ip)) => {
                ip.is_loopback() || ip.is_private() || ip.is_link_local()
            }
            Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local(),
            Err(_) => host == "localhost" || host.ends_with(".local"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(address: &str) -> Invite {
        Invite {
            address: address.into(),
            fingerprint: Some("ab".repeat(32).parse().unwrap()),
        }
    }

    #[test]
    fn links_are_read_back() {
        for address in [
            "example.org",
            "example.org:7443",
            "[2001:db8::1]:7443",
            "teamsay.global:k7f3q2",
        ] {
            let i = invite(address);
            assert_eq!(Invite::parse(&format!(" {}\n", i.link())), Some(i.clone()));
            let app = i.link().replace(PAGE, "teamsay://join/");
            assert_eq!(Invite::parse(&app), Some(i));
        }
        let bare = Invite::parse("teamsay://join/example.org/").unwrap();
        assert_eq!(
            (bare.address.as_str(), bare.fingerprint),
            ("example.org", None)
        );
    }

    #[test]
    fn odd_links_are_refused() {
        for bad in [
            "",
            "example.org",
            "teamsay://join/",
            "teamsay://quit",
            "teamsay://join/a b",
            "teamsay://join/example.org/zz",
            "https://elsewhere.org/join#example.org",
        ] {
            assert_eq!(Invite::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn local_addresses_are_told_apart() {
        for a in [
            "192.168.0.5",
            "127.0.0.1:7443",
            "localhost",
            "[::1]:7443",
            "nas.local",
            "192.168.0.5:7443:k7f3q2",
        ] {
            assert!(invite(a).is_local(), "{a}");
        }
        for a in [
            "example.org",
            "teamsay.global:k7f3q2",
            "8.8.8.8:7443",
            "[2001:db8::1]:7443",
        ] {
            assert!(!invite(a).is_local(), "{a}");
        }
    }
}
