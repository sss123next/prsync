//! STDIO transport — wraps stdin/stdout as a Transport.
//!
//! Used for `prsync --server` mode, where the prsync protocol runs
//! over the SSH tunnel's stdio (like classic rsync-over-SSH).
//!
//! # Protocol
//!
//! The peer reads from stdin and writes to stdout. Stderr is inherited
//! from the parent process (SSH daemon) for logging/errors.

use std::io::{self, Read, Write};

use anyhow::Result;

use crate::transfer::transport::Transport;

/// STDIO transport wrapping stdin/stdout.
///
/// Reads from `io::stdin()`, writes to `io::stdout()`.
pub struct StdioTransport {
    peer: String,
    closed: bool,
}

impl StdioTransport {
    /// Create a new STDIO transport.
    pub fn new(peer: &str) -> Self {
        Self {
            peer: peer.to_string(),
            closed: false,
        }
    }
}

impl Read for StdioTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        io::stdin().read(buf)
    }
}

impl Write for StdioTransport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        io::stdout().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

impl Transport for StdioTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.closed = true;
        // Flush stdout; closing stdin/stdout is not practical
        // since the process exits after close anyway.
        let _ = io::stdout().flush();
        Ok(())
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }
    }
}
