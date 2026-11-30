//! Network transports for the prsync wire protocol.
//!
//! Supported transports:
//!
//! - **TCP** — plain unencrypted TCP (fast, no security)
//! - **TLS 1.3** — encrypted via rustls with TOFU fingerprint pinning
//! - **SSH** — for `--rsync-compat` mode (future)

use std::io::{Read, Write};

use anyhow::Result;

pub mod quic;
pub mod tcp;
pub mod tls;
pub mod ssh;

/// Abstract transport trait: a bidirectional byte stream.
///
/// Implementations wrap TCP, TLS, or SSH connections and provide
/// read/write access for the frame codec.
pub trait Transport: Read + Write + Send {
    /// Human-readable peer identifier (address or hostname).
    fn peer_ident(&self) -> &str;

    /// Close the transport gracefully.
    fn close(&mut self) -> Result<()>;
}

/// Transport configuration.
#[derive(Debug, Clone)]
pub struct TransportConfig {
    /// Hostname or IP address.
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// TLS enabled.
    pub tls: bool,
    /// Peer fingerprint for TOFU (empty = trust-on-first-use).
    pub expected_fingerprint: Option<Vec<u8>>,
    /// Connection timeout in seconds.
    pub timeout_secs: u64,
    /// Socket send/receive buffer size in bytes (0 = OS default).
    pub socket_buffer_size: usize,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 8731,
            tls: false,        // TLS off by default — max throughput on LAN
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
        }
    }
}
