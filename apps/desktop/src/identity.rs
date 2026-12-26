//! The user's identity key (PRD §10, ADR-0009).
//!
//! The Ed25519 secret is kept in the system credential store (Windows Credential
//! Manager, encrypted for the Windows user; the login keychain on macOS), never in `client.cfg`. Created on first
//! use. If the store is unavailable the key lives only for this session and the
//! user is told: servers then see a new user each time.

use std::sync::Arc;

use teamsay_transport::auth::ClientKey;

const SERVICE: &str = "TeamSay";
const ACCOUNT: &str = "identity-ed25519";

pub struct Identity {
    pub key: Arc<ClientKey>,
    /// Why the key is not stored, if it is not.
    pub problem: Option<String>,
}

pub fn load_or_create() -> Identity {
    if cfg!(test) {
        return Identity {
            key: Arc::new(ClientKey::ephemeral().expect("system randomness")),
            problem: None,
        };
    }
    match from_store() {
        Ok(key) => Identity {
            key: Arc::new(key),
            problem: None,
        },
        Err(problem) => Identity {
            key: Arc::new(ClientKey::ephemeral().expect("system randomness")),
            problem: Some(problem),
        },
    }
}

/// Makes `code` from another computer the key here too; the old one is gone.
pub fn replace(code: &str) -> Option<Identity> {
    let (key, pkcs8) = ClientKey::from_code(code)?;
    let stored = if cfg!(test) {
        // Tests must not touch the identity of whoever runs them.
        Ok(())
    } else {
        keyring::Entry::new(SERVICE, ACCOUNT).and_then(|e| e.set_secret(&pkcs8))
    };
    Some(Identity {
        key: Arc::new(key),
        problem: stored.err().map(|e| e.to_string()),
    })
}

/// How long a copied key stays in the clipboard.
const COPIED: std::time::Duration = std::time::Duration::from_secs(60);

/// Puts the key as text into the clipboard, but not into its history or the cloud, and takes
/// it out again after `COPIED`.
pub fn copy(code: String) -> Result<(), String> {
    if cfg!(test) {
        // Nor may they touch the clipboard.
        return Ok(());
    }
    copy_for(code, COPIED)
}

fn copy_for(code: String, time: std::time::Duration) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    set_hidden(&mut clipboard, &code).map_err(|e| e.to_string())?;
    // It keeps the clipboard: on Linux its owner serves the text.
    std::thread::spawn(move || {
        std::thread::sleep(time);
        // Something copied since then stays.
        if clipboard.get_text().is_ok_and(|text| text == code) {
            let _ = clipboard.clear();
        }
    });
    Ok(())
}

fn set_hidden(clipboard: &mut arboard::Clipboard, text: &str) -> Result<(), arboard::Error> {
    #[cfg(target_os = "macos")]
    use arboard::SetExtApple as _;
    #[cfg(all(unix, not(target_os = "macos")))]
    use arboard::SetExtLinux as _;
    #[cfg(windows)]
    use arboard::SetExtWindows as _;
    let set = clipboard.set();
    #[cfg(windows)]
    let set = set.exclude_from_monitoring();
    #[cfg(not(windows))]
    let set = set.exclude_from_history();
    set.text(text)
}

fn from_store() -> Result<ClientKey, String> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| e.to_string())?;
    match entry.get_secret() {
        // A stored secret that does not parse is left alone: overwriting it would
        // lose the identity for good.
        Ok(pkcs8) => ClientKey::from_pkcs8(&pkcs8)
            .map_err(|e| format!("stored key is unreadable ({e}); not replaced")),
        Err(keyring::Error::NoEntry) => {
            let (key, pkcs8) = ClientKey::generate().map_err(|e| e.to_string())?;
            entry.set_secret(&pkcs8).map_err(|e| e.to_string())?;
            Ok(key)
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The workflow runs it: a person's clipboard is left alone.
    #[test]
    #[ignore = "changes the clipboard"]
    fn a_copied_key_leaves_the_clipboard() {
        let text = || arboard::Clipboard::new().unwrap().get_text().ok();
        copy_for("teamsay-key-1".into(), Duration::from_secs(1)).unwrap();
        assert_eq!(text().as_deref(), Some("teamsay-key-1"));
        std::thread::sleep(Duration::from_secs(3));
        assert_ne!(text().as_deref(), Some("teamsay-key-1"));
        // What somebody has copied in the meantime stays.
        copy_for("teamsay-key-2".into(), Duration::from_secs(1)).unwrap();
        let mut other = arboard::Clipboard::new().unwrap();
        other.set_text("something else").unwrap();
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(text().as_deref(), Some("something else"));
    }
}
