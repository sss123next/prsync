//! Plain TCP transport — unencrypted, for LAN or local testing.
//!
//! Provides the same `Transport` trait as TLS but without any
//! encryption or authentication overhead.
//!
//! Performance tuning:
//! - `TCP_NODELAY` set on all connections
//! - Socket send/receive buffers configurable via `socket_buffer_size`

use std::io::{Read, Write};
use std::net::TcpStream;

use anyhow::{Context, Result};

use super::Transport;

/// Apply performance tuning to a TCP stream.
fn tune_stream(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)
}

/// Set socket buffer size if non-zero, using libc::setsockopt
/// (std TcpStream removed set_send/recv_buffer_size in nightly 1.102).
fn set_bufsize(stream: &TcpStream, size: usize) {
    if size == 0 {
        return;
    }
    use std::os::unix::io::AsRawFd;
    let fd = stream.as_raw_fd();
    let s = size.min(libc::c_int::MAX as usize) as libc::c_int;
    // SAFETY: fd is valid, size fits in c_int
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            &s as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            &s as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

/// Plain TCP transport wrapper.
pub struct TcpTransport {
    stream: TcpStream,
    peer: String,
}

impl TcpTransport {
    /// Connect to a TCP server.
    ///
    /// `socket_buf_size` — send/recv buffer size in bytes (0 = OS default).
    pub fn connect(host: &str, port: u16, socket_buf_size: usize) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let stream =
            TcpStream::connect(&addr).with_context(|| format!("failed to connect to {addr}"))?;
        tune_stream(&stream)?;
        set_bufsize(&stream, socket_buf_size);
        let peer = addr;
        Ok(Self { stream, peer })
    }

    /// Listen for a single incoming connection.
    ///
    /// `socket_buf_size` — send/recv buffer size in bytes (0 = OS default).
    pub fn accept(host: &str, port: u16, socket_buf_size: usize) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let listener = std::net::TcpListener::bind(&addr)
            .with_context(|| format!("failed to bind to {addr}"))?;
        let (stream, peer_addr) = listener
            .accept()
            .context("failed to accept TCP connection")?;
        tune_stream(&stream)?;
        set_bufsize(&stream, socket_buf_size);
        let peer = peer_addr.to_string();
        Ok(Self { stream, peer })
    }

    /// Wrap an already-accepted TcpStream.
    pub fn from_stream(stream: TcpStream) -> Self {
        tune_stream(&stream).ok();
        let peer = stream
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_default();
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

    fn close_write(&mut self) -> Result<()> {
        self.stream
            .shutdown(std::net::Shutdown::Write)
            .context("TCP shutdown write")?;
        Ok(())
    }
}
