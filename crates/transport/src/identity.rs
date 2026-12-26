//! Server certificate identity and SHA-256 fingerprints.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::str::FromStr;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::TransportError;

pub const CERT_FILE: &str = "server-cert.der";
pub const KEY_FILE: &str = "server-key.der";

/// SHA-256 of a DER-encoded certificate.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    pub fn of(cert: &CertificateDer<'_>) -> Self {
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, cert.as_ref());
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_ref());
        Self(out)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Uppercase hex pairs separated by colons, as browsers show certificate hashes.
impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(":")?;
            }
            write!(f, "{b:02X}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

/// Accepts 64 hex digits, with or without `:` separators, any case.
impl FromStr for Fingerprint {
    type Err = TransportError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex: Vec<u8> = s.bytes().filter(|&b| b != b':').collect();
        if hex.len() != 64 {
            return Err(TransportError::InvalidFingerprint);
        }
        let mut out = [0u8; 32];
        for (i, pair) in hex.as_chunks::<2>().0.iter().enumerate() {
            let hi = hex_val(pair[0]).ok_or(TransportError::InvalidFingerprint)?;
            let lo = hex_val(pair[1]).ok_or(TransportError::InvalidFingerprint)?;
            out[i] = (hi << 4) | lo;
        }
        Ok(Self(out))
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The server's certificate and private key.
pub struct ServerIdentity {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
}

impl ServerIdentity {
    /// Creates a new self-signed certificate for the given DNS names / IPs.
    pub fn generate(subject_alt_names: Vec<String>) -> Result<Self, TransportError> {
        let certified = rcgen::generate_simple_self_signed(subject_alt_names)?;
        Ok(Self {
            cert: certified.cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der()),
        })
    }

    /// Loads the identity from `dir`, or creates and saves one if neither file exists.
    ///
    /// If only one of the two files is present the call fails instead of replacing
    /// it: a new certificate changes the fingerprint and every client that pinned the
    /// old one would refuse to connect (PRD §10).
    pub fn load_or_generate(
        dir: &Path,
        subject_alt_names: Vec<String>,
    ) -> Result<Self, TransportError> {
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);
        match (cert_path.exists(), key_path.exists()) {
            (true, true) => {
                let cert = CertificateDer::from(fs::read(&cert_path)?);
                let key = PrivatePkcs8KeyDer::from(fs::read(&key_path)?);
                Ok(Self { cert, key })
            }
            (false, false) => {
                fs::create_dir_all(dir)?;
                let id = Self::generate(subject_alt_names)?;
                write_new(&key_path, id.key.secret_pkcs8_der(), true)?;
                write_new(&cert_path, id.cert.as_ref(), false)?;
                Ok(id)
            }
            _ => Err(TransportError::InvalidIdentity(format!(
                "only one of {CERT_FILE} and {KEY_FILE} exists in {}; restore the missing file \
                 or remove both to create a new certificate (clients will need to re-confirm it)",
                dir.display()
            ))),
        }
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&self.cert)
    }

    pub(crate) fn cert_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![self.cert.clone()]
    }

    pub(crate) fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(self.key.clone_key())
    }
}

/// Creates `path`, failing if it already exists. Secret files are owner-only on Unix.
fn write_new(path: &Path, bytes: &[u8], secret: bool) -> std::io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = secret;
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_round_trips_through_text() {
        let id = ServerIdentity::generate(vec!["localhost".into()]).unwrap();
        let fp = id.fingerprint();
        let text = fp.to_string();
        assert_eq!(text.len(), 32 * 3 - 1);
        assert_eq!(text.parse::<Fingerprint>().unwrap(), fp);
        assert_eq!(
            text.replace(':', "")
                .to_lowercase()
                .parse::<Fingerprint>()
                .unwrap(),
            fp
        );
    }

    #[test]
    fn rejects_bad_fingerprints() {
        assert!("".parse::<Fingerprint>().is_err());
        assert!("AB:CD".parse::<Fingerprint>().is_err());
        assert!("zz".repeat(32).parse::<Fingerprint>().is_err());
        assert!("ab".repeat(33).parse::<Fingerprint>().is_err());
    }

    #[test]
    fn identity_persists_and_refuses_partial_state() {
        let dir = std::env::temp_dir().join(format!("teamsay-id-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let first = ServerIdentity::load_or_generate(&dir, vec!["localhost".into()]).unwrap();
        let second = ServerIdentity::load_or_generate(&dir, vec!["localhost".into()]).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());

        fs::remove_file(dir.join(KEY_FILE)).unwrap();
        assert!(matches!(
            ServerIdentity::load_or_generate(&dir, vec!["localhost".into()]),
            Err(TransportError::InvalidIdentity(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
