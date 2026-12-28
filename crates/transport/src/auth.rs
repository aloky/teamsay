//! Client identity and challenge signatures (PRD §10, ADR-0009).
//!
//! Each client has an Ed25519 key pair; the public key is its identity on every
//! server. Ed25519 comes from aws-lc-rs, the crypto provider already used by TLS.

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use teamsay_protocol::control::{
    AUTH_EXPORTER_LABEL, AUTH_EXPORTER_LEN, Nonce, PublicKey, Signature, auth_message,
};

use crate::TransportError;

/// How [`ClientKey::to_code`] begins.
const CODE: &str = "teamsay-key-";

pub fn sha256(data: &[u8]) -> [u8; 32] {
    use aws_lc_rs::digest::{SHA256, digest};
    digest(&SHA256, data)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

/// Whether `signature` (ECDSA with P-256 and SHA-256, ASN.1) of `data` was made with the key
/// whose public half is `key`, in DER.
pub fn is_signed(key: &[u8], data: &[u8], signature: &[u8]) -> bool {
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
    // The point is the end of the document.
    let Some(point) = key.len().checked_sub(65).map(|at| &key[at..]) else {
        return false;
    };
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point)
        .verify(data, signature)
        .is_ok()
}

/// A client's identity key. The secret part never leaves this type except as the
/// PKCS#8 document returned by [`ClientKey::generate`], for the caller to store.
pub struct ClientKey {
    pair: Ed25519KeyPair,
}

impl std::fmt::Debug for ClientKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientKey")
            .field("public_key", &hex(&self.public_key()))
            .finish_non_exhaustive()
    }
}

impl ClientKey {
    /// A new random key and its PKCS#8 encoding (secret: store it in the system
    /// credential store, never in plain files or logs).
    pub fn generate() -> Result<(Self, Vec<u8>), TransportError> {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| TransportError::Key("cannot generate key".into()))?;
        let pkcs8 = doc.as_ref().to_vec();
        Ok((Self::from_pkcs8(&pkcs8)?, pkcs8))
    }

    /// A key that exists only for this process (tests, benchmarks).
    pub fn ephemeral() -> Result<Self, TransportError> {
        Ok(Self::generate()?.0)
    }

    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, TransportError> {
        Ed25519KeyPair::from_pkcs8(pkcs8)
            .map(|pair| Self { pair })
            .map_err(|e| TransportError::Key(e.to_string()))
    }

    /// The secret as text, to take the identity to another computer: whoever has it is
    /// this user. The last 8 digits are a checksum.
    pub fn to_code(&self) -> Result<String, TransportError> {
        use aws_lc_rs::encoding::{AsBigEndian as _, Curve25519SeedBin};
        let seed = self.pair.seed();
        let seed: Curve25519SeedBin<'_> = seed
            .and_then(|s| s.as_be_bytes())
            .map_err(|_| TransportError::Key("cannot read the key".into()))?;
        let seed = seed.as_ref();
        Ok(format!("{CODE}{}{}", hex(seed), hex(&sha256(seed)[..4])))
    }

    /// The key from [`ClientKey::to_code`] and its PKCS#8 encoding to store. Spaces and
    /// line breaks do not matter. `None`: not a code, or a mistake in it.
    pub fn from_code(code: &str) -> Option<(Self, Vec<u8>)> {
        /// Everything of a PKCS#8 v1 document but the 32 bytes of the secret.
        const HEAD: [u8; 16] = [
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        let code: String = code.split_whitespace().collect();
        let digits = code.strip_prefix(CODE)?.as_bytes();
        if digits.len() != 72 {
            return None;
        }
        let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
        let bytes: Vec<u8> = digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| byte(b))
            .collect::<Option<_>>()?;
        let (seed, sum) = bytes.split_at(32);
        if sha256(seed)[..4] != *sum {
            return None;
        }
        let pkcs8 = [&HEAD, seed].concat();
        Some((Self::from_pkcs8(&pkcs8).ok()?, pkcs8))
    }

    pub fn public_key(&self) -> PublicKey {
        self.pair
            .public_key()
            .as_ref()
            .try_into()
            .expect("Ed25519 public keys are 32 bytes")
    }

    /// `message` has to begin with what it is for, so that it cannot pass for another one.
    pub(crate) fn sign(&self, message: &[u8]) -> Signature {
        self.pair
            .sign(message)
            .as_ref()
            .try_into()
            .expect("Ed25519 signatures are 64 bytes")
    }

    /// Signs the authentication message for this connection.
    pub fn sign_challenge(&self, exporter: &[u8; AUTH_EXPORTER_LEN], nonce: &Nonce) -> Signature {
        let msg = auth_message(exporter, nonce, &self.public_key());
        self.sign(&msg)
    }
}

/// Checks a client's signature over the authentication message.
pub fn verify_challenge(
    public_key: &PublicKey,
    exporter: &[u8; AUTH_EXPORTER_LEN],
    nonce: &Nonce,
    signature: &Signature,
) -> bool {
    is_signed_by(
        public_key,
        &auth_message(exporter, nonce, public_key),
        signature,
    )
}

pub(crate) fn is_signed_by(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .is_ok()
}

/// A fresh random challenge.
pub fn nonce() -> Result<Nonce, TransportError> {
    let mut n = [0u8; 32];
    SystemRandom::new()
        .fill(&mut n)
        .map_err(|_| TransportError::Key("no system randomness".into()))?;
    Ok(n)
}

/// A random one-time administrator token (128 bits, hex).
pub fn new_token() -> Result<String, TransportError> {
    Ok(hex(&nonce()?[..16]))
}

/// What a server stores instead of the token. A plain hash is enough: the token is
/// random, not a password.
pub fn token_hash(token: &str) -> [u8; 32] {
    sha256(token.trim().as_bytes())
}

/// TLS keying material of this connection; equal on both ends, different on every
/// other connection.
pub fn exporter(conn: &quinn::Connection) -> Result<[u8; AUTH_EXPORTER_LEN], TransportError> {
    let mut out = [0u8; AUTH_EXPORTER_LEN];
    conn.export_keying_material(&mut out, AUTH_EXPORTER_LABEL, b"")
        .map_err(|_| TransportError::Key("TLS exporter unavailable".into()))?;
    Ok(out)
}

/// Short printable form of a public key, e.g. for logs: first 8 bytes in hex.
pub fn short_id(key: &PublicKey) -> String {
    hex(&key[..8])
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_moves_as_text() {
        let key = ClientKey::ephemeral().unwrap();
        let code = key.to_code().unwrap();
        let (moved, pkcs8) = ClientKey::from_code(&format!(" {}\n{} ", &code[..40], &code[40..]))
            .expect("spaces do not matter");
        assert_eq!(moved.public_key(), key.public_key());
        let stored = ClientKey::from_pkcs8(&pkcs8).unwrap();
        assert_eq!(stored.public_key(), key.public_key());
        let last = if code.ends_with('0') { "1" } else { "0" };
        for wrong in [
            "",
            "teamsay-key-",
            &code[1..],
            &(code[..code.len() - 1].to_owned() + last),
        ] {
            assert!(ClientKey::from_code(wrong).is_none());
        }
    }

    #[test]
    fn signatures_verify_only_for_the_same_inputs() {
        let (key, pkcs8) = ClientKey::generate().unwrap();
        let pk = key.public_key();
        let (exp, n) = ([1u8; 32], nonce().unwrap());
        let sig = key.sign_challenge(&exp, &n);
        assert!(verify_challenge(&pk, &exp, &n, &sig));
        assert!(
            !verify_challenge(&pk, &[2; 32], &n, &sig),
            "other TLS session"
        );
        assert!(!verify_challenge(&pk, &exp, &[0; 32], &sig), "other nonce");
        let other = ClientKey::ephemeral().unwrap().public_key();
        assert!(!verify_challenge(&other, &exp, &n, &sig), "other key");
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(!verify_challenge(&pk, &exp, &n, &bad));

        // The stored form restores the same identity.
        let again = ClientKey::from_pkcs8(&pkcs8).unwrap();
        assert_eq!(again.public_key(), pk);
        assert!(ClientKey::from_pkcs8(b"not a key").is_err());
    }

    #[test]
    fn nonces_differ() {
        assert_ne!(nonce().unwrap(), nonce().unwrap());
    }

    #[test]
    fn debug_does_not_print_the_secret() {
        let (key, pkcs8) = ClientKey::generate().unwrap();
        let s = format!("{key:?}");
        assert!(s.contains(&hex(&key.public_key())));
        assert!(!s.contains(&hex(&pkcs8)));
    }
}
