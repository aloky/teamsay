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
