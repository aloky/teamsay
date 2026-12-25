//! Hashes of channel passwords (ADR-0017): Argon2id with the parameters OWASP recommends
//! (19 MiB, 2 passes), the defaults of the `argon2` crate. Takes tens of milliseconds, so
//! not for async tasks.

use argon2::Argon2;
use teamsay_transport::auth;

const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
/// Salt, then hash.
pub const STORED_LEN: usize = SALT_LEN + HASH_LEN;

/// What to store, or `None` if the system has no randomness or memory.
pub fn hash(password: &str) -> Option<Vec<u8>> {
    let mut stored = auth::nonce().ok()?[..SALT_LEN].to_vec();
    let hash = derive(password, &stored)?;
    stored.extend_from_slice(&hash);
    Some(stored)
}

pub fn verify(password: &str, stored: &[u8]) -> bool {
    stored.len() == STORED_LEN
        && derive(password, &stored[..SALT_LEN]).is_some_and(|h| h == stored[SALT_LEN..])
}

fn derive(password: &str, salt: &[u8]) -> Option<[u8; HASH_LEN]> {
    let mut out = [0; HASH_LEN];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_password_fits() {
        let stored = hash("пароль").unwrap();
        assert_eq!(stored.len(), STORED_LEN);
        assert!(verify("пароль", &stored));
        assert!(!verify("парол", &stored) && !verify("", &stored));
        assert!(!verify("пароль", b"short"));
        assert_ne!(hash("пароль").unwrap(), stored, "a salt of its own");
    }
}
