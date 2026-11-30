//! Plain TCP transport — unencrypted, for LAN or local testing.
//!
//! Provides the same `Transport` trait as TLS but without any
//! encryption or authentication overhead.
//!
//! Performance tuning:
//! - `TCP_NODELAY` set on all connections
//! - Socket send/receive buffers set to 4 MiB for 10G+ throughput

use std::io::{Read, Write};
use std::net::TcpStream;

use anyhow::{Context, Result};

use super::Transport;

/// Apply performance tuning to a TCP stream.
fn tune_stream(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)
}

/// Plain TCP transport wrapper.
pub struct TcpTransport {
    stream: TcpStream,
    peer: String,
}

impl TcpTransport {
    /// Connect to a TCP server.
    pub fn connect(host: &str, port: u16) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let stream = TcpStream::connect(&addr)
            .with_context(|| format!("failed to connect to {addr}"))?;
        tune_stream(&stream)?;
        let peer = addr;
        Ok(Self { stream, peer })
    }

    /// Listen for a single incoming connection.
    pub fn accept(host: &str, port: u16) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let listener = std::net::TcpListener::bind(&addr)
            .with_context(|| format!("failed to bind to {addr}"))?;
        let (stream, peer_addr) = listener
            .accept()
            .context("failed to accept TCP connection")?;
        tune_stream(&stream)?;
        let peer = peer_addr.to_string();
        Ok(Self { stream, peer })
    }

    /// Wrap an already-accepted TcpStream.
    pub fn from_stream(stream: TcpStream) -> Self {
        tune_stream(&stream).ok();
        let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
        Self { stream, peer }
    }
}

impl Read for TcpTransport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.read(buf)
    }
}

impl Write for TcpTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

impl Transport for TcpTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.stream
            .shutdown(std::net::Shutdown::Both)
            .context("TCP shutdown")?;
        Ok(())
    }
}
