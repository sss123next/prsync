//! Network transports for the prsync wire protocol.
//!
//! Supported transports:
//!
//! - **TCP** — plain unencrypted TCP (fast, no security)
//! - **TLS 1.3** — encrypted via rustls with TOFU fingerprint pinning
//! - **QUIC** — encrypted UDP with per-stream crypto contexts
//! - **SSH** — for `--rsync-compat` mode (future)

use std::io::{Read, Write};

use anyhow::Result;

pub mod quic;
pub mod tcp;
pub mod tls;
pub mod ssh;
pub mod stdio;

/// Abstract transport trait: a bidirectional byte stream.
///
/// Implementations wrap TCP, TLS, or QUIC connections and provide
/// read/write access for the frame codec.
pub trait Transport: Read + Write + Send {
    /// Human-readable peer identifier (address or hostname).
    fn peer_ident(&self) -> &str;

    /// Close the transport gracefully.
    fn close(&mut self) -> Result<()>;

    /// Close only the write direction, signalling EOF to the peer.
    /// The read direction remains open.  Default falls back to
    /// full close for transports that don't support half-close.
    fn close_write(&mut self) -> Result<()> {
        self.close()
    }
}

/// Connection type for parallel transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ConnType {
    /// Plain TCP.
    Tcp,
    /// TLS over TCP.
    Tls,
    /// QUIC over UDP.
    Quic,
}

/// Transport configuration.
#[derive(Debug, Clone)]
pub struct TransportConfig {
    /// Hostname or IP address.
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// Connection type.
    pub conn_type: ConnType,
    /// Peer fingerprint for TOFU (empty = trust-on-first-use).
    pub expected_fingerprint: Option<Vec<u8>>,
    /// Connection timeout in seconds.
    pub timeout_secs: u64,
    /// Socket send/receive buffer size in bytes (0 = OS default).
    pub socket_buffer_size: usize,
    /// Number of parallel connections (1 = single).
    pub num_connections: usize,
    /// QUIC-specific tuning parameters (ignored for non-QUIC).
    pub quic_config: Option<quic::QuicConfig>,
}

impl TransportConfig {
    /// Create a config for a single TCP connection.
    pub fn tcp(host: &str, port: u16) -> Self {
        Self {
            host: host.to_string(),
            port,
            conn_type: ConnType::Tcp,
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
            num_connections: 1,
            quic_config: None,
        }
    }

    /// Create a config for a single TLS connection.
    pub fn tls(host: &str, port: u16) -> Self {
        Self {
            host: host.to_string(),
            port,
            conn_type: ConnType::Tls,
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
            num_connections: 1,
            quic_config: None,
        }
    }

    /// Create a config for QUIC connections.
    pub fn quic(host: &str, port: u16, config: quic::QuicConfig, num: usize) -> Self {
        Self {
            host: host.to_string(),
            port,
            conn_type: ConnType::Quic,
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
            num_connections: num.max(1),
            quic_config: Some(config),
        }
    }
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 8731,
            conn_type: ConnType::Tcp,
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
            num_connections: 1,
            quic_config: None,
        }
    }
}
