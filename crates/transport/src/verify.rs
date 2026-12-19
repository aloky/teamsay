//! Server certificate verification by fingerprint (TOFU, PRD §10, ADR-0010).

use std::sync::{Arc, Mutex};

use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

use crate::Fingerprint;

/// Which server certificate a client accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Only the certificate with this fingerprint (known server, or given by hand).
    Pinned(Fingerprint),
    /// First connection to this server: accept the certificate it presents, so the
    /// caller can remember its fingerprint (trust on first use, like SSH or
    /// TeamSpeak). Only for addresses with no remembered fingerprint.
    FirstUse,
}

/// Accepts the pinned certificate, or any on first use, and records which one the
/// server presented.
///
/// This replaces CA path validation, not verification: a server that does not hold
/// the presented certificate's private key fails the handshake signature check below,
/// in both modes.
#[derive(Debug)]
pub(crate) struct TrustVerifier {
    trust: Trust,
    provider: Arc<CryptoProvider>,
    pub(crate) presented: Arc<Mutex<Option<Fingerprint>>>,
}

impl TrustVerifier {
    pub(crate) fn new(trust: Trust, provider: Arc<CryptoProvider>) -> Self {
        Self {
            trust,
            provider,
            presented: Arc::default(),
        }
    }
}

impl ServerCertVerifier for TrustVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = Fingerprint::of(end_entity);
        if let Ok(mut p) = self.presented.lock() {
            *p = Some(fp);
        }
        let ok = match self.trust {
            Trust::Pinned(pin) => fp == pin,
            Trust::FirstUse => true,
        };
        if ok {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
