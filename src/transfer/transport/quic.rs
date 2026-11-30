//! QUIC transport — encrypted UDP with built-in multiplexing.
//!
//! Uses `quinn` with a tokio runtime for blocking I/O. QUIC provides
//! TLS 1.3 encryption and stream multiplexing over a single UDP port,
//! replacing both TCP and TLS transports.
//!
//! # Performance characteristics
//!
//! - No TCP head-of-line blocking (independent streams)
//! - 0-RTT reconnection on subsequent connections
//! - Always encrypted (no `--no-tls` equivalent)
//! - Single UDP port replaces multiple TCP connections for parallel streams
//!
//! # Certificate handling
//!
//! QUIC always uses TLS 1.3. For LAN use, a self-signed certificate is
//! generated at runtime (same as the TLS transport). The client validates
//! via TOFU fingerprint pinning — the server's certificate SHA-256
//! fingerprint is recorded on first connection and checked thereafter.

use std::future::IntoFuture;
use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;

use anyhow::{Context, Result};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use tokio::runtime::Runtime;

use super::Transport;

/// Default QUIC port.
const QUIC_DEFAULT_PORT: u16 = 8731;

/// QUIC transport wrapping a quinn connection and bi-directional stream.
pub struct QuicTransport {
    /// Tokio runtime for driving async I/O.
    runtime: Runtime,
    /// The QUIC endpoint (must outlive connection/streams).
    endpoint: quinn::Endpoint,
    /// The QUIC connection.
    #[allow(dead_code)]
    connection: quinn::Connection,
    /// Bidirectional send stream.
    send: quinn::SendStream,
    /// Bidirectional receive stream.
    recv: quinn::RecvStream,
    /// Peer address for identification.
    peer: String,
}

impl QuicTransport {
    /// Connect to a QUIC server.
    ///
    /// `host` can be a hostname or IP. `port` defaults to 8731 if 0.
    /// If `expected_fingerprint` is `Some`, the server's certificate
    /// is verified against it. If `None`, TOFU mode (accept any cert
    /// on first use).
    pub fn connect(
        host: &str,
        port: u16,
        expected_fingerprint: Option<&[u8]>,
    ) -> Result<Self> {
        let port = if port == 0 { QUIC_DEFAULT_PORT } else { port };
        let addr = format!("{host}:{port}");
        let server_addr: SocketAddr = addr
            .to_socket_addrs()?
            .next()
            .with_context(|| format!("could not resolve {addr}"))?;

        let runtime = Runtime::new().context("failed to create tokio runtime")?;

        // Build rustls client config with or without fingerprint verification
        let tls_config = if let Some(fp) = expected_fingerprint {
            Arc::new(
                rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(
                        crate::transfer::transport::tls::FingerprintVerifier {
                            expected: fp.to_vec(),
                        },
                    ))
                    .with_no_client_auth(),
            )
        } else {
            Arc::new(
                rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(
                        crate::transfer::transport::tls::TofuVerifier,
                    ))
                    .with_no_client_auth(),
            )
        };

        let quic_client_config = QuicClientConfig::try_from(tls_config)
            .map_err(|e| anyhow::anyhow!("failed to create QUIC client config: {e}"))?;

        let mut client_config = quinn::ClientConfig::new(Arc::new(quic_client_config));
        client_config.transport_config(Arc::new({
            let mut config = quinn::TransportConfig::default();
            config.max_concurrent_bidi_streams(quinn::VarInt::from_u32(4));
            config
        }));

        // Bind local UDP socket for client endpoint
        let local_addr: SocketAddr = if server_addr.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };

        // Enter tokio context so that quinn::TokioRuntime can spawn tasks
        let _guard = runtime.enter();

        let socket = UdpSocket::bind(local_addr)
            .context("failed to bind UDP socket")?;

        let mut endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            None,
            socket,
            Arc::new(quinn::TokioRuntime),
        )
        .context("failed to create QUIC endpoint")?;

        drop(_guard);

        // Set the custom client config
        endpoint.set_default_client_config(client_config);

        let hostname_str = host.to_string();
        let connecting = endpoint.connect(server_addr, &hostname_str)
            .context("failed to initiate QUIC connection")?;

        let connection = runtime
            .block_on(connecting)
            .context("QUIC connection failed")?;

        let (send, recv) = runtime
            .block_on(connection.open_bi())
            .context("failed to open bidirectional QUIC stream")?;

        let peer = format!("{host}:{port}");

        Ok(Self {
            runtime,
            endpoint,
            connection,
            send,
            recv,
            peer,
        })
    }
}

impl Read for QuicTransport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.runtime
            .block_on(self.recv.read(buf))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))?
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "QUIC stream closed"))
    }
}

impl Write for QuicTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.runtime
            .block_on(self.send.write(buf))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Transport for QuicTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.send.finish()?;
        self.connection.close(0u32.into(), b"bye");
        self.runtime.block_on(self.endpoint.wait_idle());
        Ok(())
    }
}

// ── Server-side ─────────────────────────────────────────────────

/// Accept an incoming QUIC connection.
///
/// Binds to the given address, accepts one connection, and returns
/// a `QuicTransport` for the first bidirectional stream.
///
/// `cert_pem` and `key_pem` are PEM-encoded certificate and private key
/// (self-signed is fine for LAN use).
pub fn accept_quic(
    host: &str,
    port: u16,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<QuicTransport> {
    use pem::parse;

    let port = if port == 0 { QUIC_DEFAULT_PORT } else { port };
    let addr = format!("{host}:{port}");
    let listen_addr: SocketAddr = addr
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("could not resolve {addr}"))?;

    let runtime = Runtime::new().context("failed to create tokio runtime")?;

    // Parse PEM certificate
    let cert_pem_str = std::str::from_utf8(cert_pem)?;
    let cert_parsed = parse(cert_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse cert PEM: {e}"))?;
    let cert_der = rustls::pki_types::CertificateDer::from(cert_parsed.contents().to_vec());

    // Parse PEM private key
    let key_pem_str = std::str::from_utf8(key_pem)?;
    let key_parsed = parse(key_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse key PEM: {e}"))?;
    let key_der = rustls::pki_types::PrivateKeyDer::from(
        rustls::pki_types::PrivatePkcs8KeyDer::from(key_parsed.contents().to_vec()),
    );

    // Build rustls server config
    let tls_config = Arc::new(
        rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .context("failed to build TLS server config")?,
    );

    let quic_server_config = QuicServerConfig::try_from(tls_config)
        .map_err(|e| anyhow::anyhow!("failed to create QUIC server config: {e}"))?;

    let server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_server_config));

    // Enter tokio context so that quinn::TokioRuntime can spawn tasks
    let _guard = runtime.enter();

    let socket = UdpSocket::bind(listen_addr)
        .context("failed to bind QUIC server UDP socket")?;

    let mut endpoint = quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        Some(server_config),
        socket,
        Arc::new(quinn::TokioRuntime),
    )
    .context("failed to create QUIC server endpoint")?;

    drop(_guard);

    // Accept a single connection.
    // `endpoint.accept()` returns a Future yielding `Option<Incoming>`.
    let incoming = runtime
        .block_on(endpoint.accept())
        .context("QUIC server endpoint closed unexpectedly")?;

    // `Incoming` implements `IntoFuture` with `Output = Result<Connection, ConnectionError>`.
    // Use `.into_future()` to obtain the future, then block on it.
    let connection = runtime
        .block_on(incoming.into_future())
        .context("QUIC handshake failed")?;

    let peer = connection.remote_address().to_string();

    let (send, recv) = runtime
        .block_on(connection.accept_bi())
        .context("failed to accept bidirectional stream")?;

    Ok(QuicTransport {
        runtime,
        endpoint,
        connection,
        send,
        recv,
        peer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quic_transport_is_send() {
        fn check_send<T: Send>() {}
        check_send::<QuicTransport>();
    }
}
