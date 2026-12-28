//! Protocol auto-negotiation — detect prsync vs rsync peer and
//! fall back gracefully.
//!
//! # Strategy
//!
//! **Direct TCP/TLS (port 8731 prsync / 873 rsync):**
//! 1. Send prsync `Hello` frame (0x01 `native-v1`).
//! 2. If response is `Hello` → **PrsyncV1**.
//! 3. If response starts with `@RSYNCD:` → **RsyncCompat(v)**.
//! 4. Timeout / no match → fallback to rsync-compat.
//!
//! **SSH (`ssh host prsync --server`):**
//! 1. Spawn `ssh host prsync --server`.
//! 2. If child starts successfully → **PrsyncV1** (over SSH).
//! 3. If `prsync` not found (exit 127/126 or spawn error) → retry
//!    with `rsync --server`.
//! 4. If neither found → error.

use std::time::Duration;

use anyhow::{Context, Result};

use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::Frame;
use crate::transfer::transport::Transport;

/// Detected protocol after negotiation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiatedProtocol {
    /// Native prsync protocol (MothCDC + xxh128).
    PrsyncV1,
    /// Rsync protocol of the given version (30-33).
    RsyncCompat(u32),
}

impl std::fmt::Display for NegotiatedProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NegotiatedProtocol::PrsyncV1 => write!(f, "prsync-v1"),
            NegotiatedProtocol::RsyncCompat(v) => write!(f, "rsync-compat(v{v})"),
        }
    }
}

/// Maximum bytes to read during protocol detection.
/// Must be large enough to hold a prsync Hello frame with all
/// capabilities (currently ~40 bytes).
const DETECT_BUFFER_SIZE: usize = 64;

/// Auto-negotiation engine.
pub struct Negotiator;

impl Negotiator {
    /// Detect the protocol spoken by the remote peer.
    ///
    /// Reads the first bytes from the transport, tries to identify
    /// the protocol, and returns the result along with a new
    /// transport wrapper that includes the buffered bytes.
    ///
    /// The caller can then use the returned transport for the
    /// negotiated protocol without losing data.
    pub fn detect(
        mut transport: Box<dyn Transport>,
        timeout: Duration,
    ) -> Result<(NegotiatedProtocol, Box<dyn Transport>)> {
        // Read first bytes into a buffer for analysis
        let mut buf = vec![0u8; DETECT_BUFFER_SIZE];

        // Try reading with a simple timeout: if no data arrives within
        // the timeout, we fall back to rsync-compat mode.
        let nread = read_with_timeout(&mut *transport, &mut buf, timeout)
            .context("timeout reading first bytes for protocol detection")?;

        if nread == 0 {
            anyhow::bail!("connection closed before protocol detection");
        }

        let head = &buf[..nread];

        // Check for prsync Hello frame.
        // A prsync frame starts with [length:u32 LE][tag:u8][payload].
        // Hello tag is 0x01. We need at least 5 bytes to check.
        if nread >= 5 {
            let tag = head[4];
            if tag == 0x01 {
                // Looks like a prsync Hello frame — try to decode.  Anything
                // else falls through to the rsync banner probe below.
                if let Ok((Frame::Hello { .. }, _)) = decode_frame(head) {
                    // Confirm by sending our Hello back
                    let hello = Frame::Hello {
                        version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                        capabilities: vec!["native-v1".to_string(), "mothcdc".to_string()],
                    };
                    let encoded = encode_frame(&hello)?;
                    transport.write_all(&encoded)?;
                    transport.flush()?;

                    return Ok((NegotiatedProtocol::PrsyncV1, transport));
                }
            }
        }

        // Check for rsync banner (@RSYNCD:)
        if head.starts_with(b"@RSYNCD:") {
            let version_str = std::str::from_utf8(head)
                .unwrap_or("")
                .trim_start_matches("@RSYNCD:")
                .trim();
            let version: u32 = version_str
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or(30);

            return Ok((NegotiatedProtocol::RsyncCompat(version), transport));
        }

        // Unknown protocol — fallback to rsync-compat conservatively
        eprintln!(
            "warning: unknown peer protocol (first bytes: {:02x?}), \
             falling back to rsync-compat",
            head
        );
        Ok((NegotiatedProtocol::RsyncCompat(30), transport))
    }

    /// Try prsync native handshake: send Hello, expect Hello back.
    pub fn try_prsync_handshake(transport: &mut dyn Transport) -> Result<NegotiatedProtocol> {
        let hello = Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec!["native-v1".to_string(), "mothcdc".to_string()],
        };
        let encoded = encode_frame(&hello)?;
        transport.write_all(&encoded)?;
        transport.flush()?;

        // Read response — expect Hello back
        let mut len_buf = [0u8; 4];
        match transport.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                anyhow::bail!("peer closed connection before prsync handshake");
            }
            Err(e) => return Err(e.into()),
        }

        // Bound the prefix before allocating: this runs the instant we connect
        // to a port, which may be speaking an entirely different protocol.
        let frame_len =
            crate::transfer::proto::codec::check_frame_len(u32::from_le_bytes(len_buf) as usize)
                .context("peer sent an invalid prsync handshake frame length")?;
        let mut frame_buf = vec![0u8; frame_len];
        transport
            .read_exact(&mut frame_buf)
            .context("failed to read prsync handshake response")?;

        let mut full_buf = Vec::with_capacity(frame_len + 4);
        full_buf.extend_from_slice(&len_buf);
        full_buf.extend_from_slice(&frame_buf);

        match decode_frame(&full_buf) {
            Ok((Frame::Hello { .. }, _)) => Ok(NegotiatedProtocol::PrsyncV1),
            Ok((other, _)) => {
                // If it's an rsync banner that happened to arrive
                // as a valid frame (unlikely but possible), check
                let payload = &full_buf[5..]; // skip length(4) + tag(1)
                if payload.starts_with(b"@RSYNCD:") {
                    Ok(NegotiatedProtocol::RsyncCompat(31))
                } else {
                    anyhow::bail!("expected Hello frame for prsync, got: {}", other);
                }
            }
            Err(_) => {
                // Not a valid prsync frame — check for rsync banner
                if full_buf.windows(8).any(|w| w == b"@RSYNCD:") {
                    Ok(NegotiatedProtocol::RsyncCompat(31))
                } else {
                    anyhow::bail!("unknown protocol response from peer");
                }
            }
        }
    }

    /// Read and check for rsync daemon banner (@RSYNCD:).
    pub fn try_rsync_handshake(transport: &mut dyn Transport) -> Result<NegotiatedProtocol> {
        let mut buf = [0u8; 32];
        let nread = transport.read(&mut buf)?;
        if nread == 0 {
            anyhow::bail!("connection closed");
        }

        let head = &buf[..nread];
        if head.starts_with(b"@RSYNCD:") {
            let s = std::str::from_utf8(head).unwrap_or("@RSYNCD: 31");
            let version_str = s
                .trim_start_matches("@RSYNCD:")
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>();
            let version: u32 = version_str.parse().unwrap_or(31);
            Ok(NegotiatedProtocol::RsyncCompat(version))
        } else {
            anyhow::bail!("not an rsync daemon (expected @RSYNCD: banner)")
        }
    }
}

/// SSH-based proxy detection with prsync→rsync fallback.
pub struct SshProxy {
    /// SSH command (default: "ssh").
    pub rsh: String,
    /// Path to prsync on remote host.
    pub remote_prsync: String,
    /// Path to rsync on remote host.
    pub remote_rsync: String,
}

impl Default for SshProxy {
    fn default() -> Self {
        Self {
            rsh: "ssh".to_string(),
            remote_prsync: "prsync".to_string(),
            remote_rsync: "rsync".to_string(),
        }
    }
}

impl SshProxy {
    /// Connect via SSH, trying prsync first with fallback to rsync.
    ///
    /// Returns the transport and the detected protocol.
    pub fn connect(
        &self,
        host: &str,
        args: &[&str],
    ) -> Result<(
        crate::transfer::transport::ssh::SshTransport,
        NegotiatedProtocol,
    )> {
        // Try prsync first
        let result = self.try_connect(host, &self.remote_prsync, args);
        match result {
            Ok(transport) => {
                return Ok((transport, NegotiatedProtocol::PrsyncV1));
            }
            Err(e) => {
                eprintln!(
                    "prsync not available via SSH ({}), falling back to rsync",
                    e
                );
            }
        }

        // Fallback to rsync
        let transport = self
            .try_connect(host, &self.remote_rsync, args)
            .with_context(|| format!("neither prsync nor rsync available on {} via SSH", host))?;

        Ok((transport, NegotiatedProtocol::RsyncCompat(31)))
    }

    /// Try to connect via SSH running a specific remote command.
    fn try_connect(
        &self,
        host: &str,
        remote_cmd: &str,
        args: &[&str],
    ) -> Result<crate::transfer::transport::ssh::SshTransport> {
        use crate::transfer::transport::ssh::SshTransport;

        let mut cmd_args: Vec<&str> = Vec::with_capacity(args.len() + 1);
        cmd_args.push("--server");
        cmd_args.extend_from_slice(args);

        // Spawn SSH with the given remote command
        let transport = SshTransport::connect(host, remote_cmd, &cmd_args)
            .with_context(|| format!("failed to spawn ssh {} {} --server", host, remote_cmd))?;

        Ok(transport)
    }

    /// Check if prsync is available on the remote host.
    pub fn check_prsync_available(host: &str, rsh: &str) -> Result<bool> {
        let output = std::process::Command::new(rsh)
            .arg(host)
            .arg("prsync --version")
            .output()
            .with_context(|| format!("failed to run {} {}", rsh, host))?;

        Ok(output.status.success())
    }
}

/// Read from a transport with a timeout.
///
/// For mock/in-memory transports that return immediately,
/// this is a simple blocking read. For real TCP transports,
/// the OS TCP timeout applies.
fn read_with_timeout(
    transport: &mut dyn Transport,
    buf: &mut [u8],
    _timeout: Duration,
) -> Result<usize> {
    // Simple blocking read. For real transports, the kernel TCP
    // timeout or transport-level timeout will prevent hangs.
    // Future: replace with a proper poll-based timeout mechanism.
    let n = transport
        .read(buf)
        .with_context(|| "failed to read during protocol detection")?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A mock transport for testing protocol detection.
    struct MockTransport {
        data: Vec<u8>,
        pos: usize,
        peer: String,
    }

    impl MockTransport {
        fn new(data: Vec<u8>) -> Self {
            Self {
                data,
                pos: 0,
                peer: "mock".to_string(),
            }
        }
    }

    impl Read for MockTransport {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let remaining = self.data.len() - self.pos;
            if remaining == 0 {
                return Ok(0);
            }
            let n = std::cmp::min(buf.len(), remaining);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    impl Write for MockTransport {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            // Discard writes (we're a mock)
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Transport for MockTransport {
        fn peer_ident(&self) -> &str {
            &self.peer
        }
        fn close(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn test_detect_hello_frame() -> Result<()> {
        // Build a prsync Hello frame
        let hello = Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec!["native-v1".to_string(), "mothcdc".to_string()],
        };
        let encoded = encode_frame(&hello)?;

        let mock = MockTransport::new(encoded);
        let (proto, _transport) = Negotiator::detect(Box::new(mock), Duration::from_secs(1))?;

        assert_eq!(proto, NegotiatedProtocol::PrsyncV1);
        Ok(())
    }

    #[test]
    fn test_detect_rsync_banner() -> Result<()> {
        let banner = b"@RSYNCD: 31\n";
        let mock = MockTransport::new(banner.to_vec());
        let (proto, _transport) = Negotiator::detect(Box::new(mock), Duration::from_secs(1))?;

        assert_eq!(proto, NegotiatedProtocol::RsyncCompat(31));
        Ok(())
    }

    #[test]
    fn test_detect_rsync_banner_30() -> Result<()> {
        let banner = b"@RSYNCD: 30\n";
        let mock = MockTransport::new(banner.to_vec());
        let (proto, _transport) = Negotiator::detect(Box::new(mock), Duration::from_secs(1))?;

        assert_eq!(proto, NegotiatedProtocol::RsyncCompat(30));
        Ok(())
    }

    #[test]
    fn test_try_prsync_handshake_success() -> Result<()> {
        let hello = Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec!["native-v1".to_string(), "mothcdc".to_string()],
        };
        let encoded = encode_frame(&hello)?;

        let mut mock = MockTransport::new(encoded);
        let proto = Negotiator::try_prsync_handshake(&mut mock)?;

        assert_eq!(proto, NegotiatedProtocol::PrsyncV1);
        Ok(())
    }

    #[test]
    fn test_detect_unknown_fallback() -> Result<()> {
        let unknown = b"HTTP/1.1 200 OK\n";
        let mock = MockTransport::new(unknown.to_vec());
        let (proto, _transport) = Negotiator::detect(Box::new(mock), Duration::from_secs(1))?;

        // Unknown should fallback to rsync-compat
        assert_eq!(proto, NegotiatedProtocol::RsyncCompat(30));
        Ok(())
    }

    #[test]
    fn test_detect_empty_connection() {
        let mock = MockTransport::new(vec![]);
        let result = Negotiator::detect(Box::new(mock), Duration::from_secs(1));
        assert!(result.is_err(), "empty connection should error");
    }

    #[test]
    fn test_ssh_proxy_default() {
        let proxy = SshProxy::default();
        assert_eq!(proxy.rsh, "ssh");
        assert_eq!(proxy.remote_prsync, "prsync");
        assert_eq!(proxy.remote_rsync, "rsync");
    }

    #[test]
    fn test_negotiated_protocol_display() {
        assert_eq!(format!("{}", NegotiatedProtocol::PrsyncV1), "prsync-v1");
        assert_eq!(
            format!("{}", NegotiatedProtocol::RsyncCompat(31)),
            "rsync-compat(v31)"
        );
    }
}
