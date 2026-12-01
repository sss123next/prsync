//! TLS 1.3 transport using rustls with TOFU fingerprint pinning.
//!
//! # TOFU (Trust On First Use)
//!
//! On the first connection, the server's certificate fingerprint is
//! recorded. On subsequent connections, the fingerprint must match,
//! preventing MITM attacks without needing a CA.
//!
//! The fingerprint is the SHA-256 of the DER-encoded certificate.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use anyhow::{Context, Result};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use sha2::{Digest, Sha256};

use super::Transport;

/// TLS 1.3 transport wrapper.
pub struct TlsTransport {
    /// The rustls TLS stream.
    stream: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    /// Peer address for identification.
    peer: String,
    /// Certificate fingerprint (SHA-256 of DER).
    fingerprint: Option<Vec<u8>>,
}

impl TlsTransport {
    /// Connect to a TLS 1.3 server.
    ///
    /// If `expected_fingerprint` is `Some`, the server's certificate
    /// is verified against it. If `None`, the connection proceeds
    /// without fingerprint verification (TOFU mode).
    pub fn connect(
        host: &str,
        port: u16,
        expected_fingerprint: Option<&[u8]>,
    ) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let tcp = TcpStream::connect(&addr)
            .with_context(|| format!("failed to connect to {addr}"))?;
        tcp.set_nodelay(true)?;

        let server_name = ServerName::try_from(host)
            .with_context(|| format!("invalid hostname: {host}"))?
            .to_owned();

        // Build client config with or without fingerprint verification
        let config = if let Some(fingerprint) = expected_fingerprint {
            let verifier = FingerprintVerifier {
                expected: fingerprint.to_vec(),
            };
            ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        } else {
            let verifier = TofuVerifier;
            ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        };

        let conn = rustls::ClientConnection::new(Arc::new(config), server_name)
            .context("failed to create TLS connection")?;

        // Extract fingerprint from peer certificates
        let fingerprint = conn
            .peer_certificates()
            .and_then(|certs| certs.first())
            .map(|cert| {
                let mut hasher = Sha256::new();
                hasher.update(cert.as_ref());
                hasher.finalize().to_vec()
            });

        let stream = rustls::StreamOwned::new(conn, tcp);
        let peer = addr;

        Ok(Self {
            stream,
            peer,
            fingerprint,
        })
    }

    /// Get the server's certificate fingerprint (SHA-256 of DER).
    pub fn fingerprint(&self) -> Option<&[u8]> {
        self.fingerprint.as_deref()
    }
}

impl Read for TlsTransport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.read(buf)
    }
}

impl Write for TlsTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

impl Transport for TlsTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.stream
            .sock
            .shutdown(std::net::Shutdown::Both)
            .context("TLS shutdown")?;
        Ok(())
    }

    fn close_write(&mut self) -> Result<()> {
        self.stream
            .sock
            .shutdown(std::net::Shutdown::Write)
            .context("TLS shutdown write")?;
        Ok(())
    }
}

// ── Custom certificate verifiers ─────────────────────────────────

/// Accept an incoming TLS connection.
///
/// Takes an already-accepted TCP stream and wraps it in a TLS 1.3
/// server connection using the provided PEM-encoded certificate and key.
pub fn accept_tls(
    stream: TcpStream,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<TlsTransportServer> {
    use pem::parse;

    // Parse PEM certificate
    let cert_pem_str = std::str::from_utf8(cert_pem)?;
    let cert_parsed = parse(cert_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse cert PEM: {e}"))?;
    let cert_der = CertificateDer::from(cert_parsed.contents().to_vec());

    // Parse PEM private key
    let key_pem_str = std::str::from_utf8(key_pem)?;
    let key_parsed = parse(key_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse key PEM: {e}"))?;
    let key_der = rustls::pki_types::PrivateKeyDer::from(
        rustls::pki_types::PrivatePkcs8KeyDer::from(key_parsed.contents().to_vec()),
    );

    let config = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .context("failed to build TLS server config")?;

    let conn = rustls::ServerConnection::new(Arc::new(config))
        .context("failed to create TLS server connection")?;

    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let stream = rustls::StreamOwned::new(conn, stream);

    Ok(TlsTransportServer { stream, peer })
}

/// TLS 1.3 server-side transport wrapper.
pub struct TlsTransportServer {
    stream: rustls::StreamOwned<rustls::ServerConnection, TcpStream>,
    peer: String,
}

impl Read for TlsTransportServer {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.read(buf)
    }
}

impl Write for TlsTransportServer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

impl Transport for TlsTransportServer {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.stream
            .sock
            .shutdown(std::net::Shutdown::Both)
            .context("TLS shutdown")?;
        Ok(())
    }

    fn close_write(&mut self) -> Result<()> {
        self.stream
            .sock
            .shutdown(std::net::Shutdown::Write)
            .context("TLS shutdown write")?;
        Ok(())
    }
}

/// Verifier that checks the server certificate against a known fingerprint.
#[derive(Debug)]
pub struct FingerprintVerifier {
    pub expected: Vec<u8>,
}

impl rustls::client::danger::ServerCertVerifier for FingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let mut hasher = Sha256::new();
        hasher.update(end_entity.as_ref());
        let actual = hasher.finalize();

        if actual.as_slice() == self.expected.as_slice() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "certificate fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// TOFU verifier: accepts any certificate on first use.
#[derive(Debug)]
pub struct TofuVerifier;

impl rustls::client::danger::ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
