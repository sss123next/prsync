//! SSH transport — wraps an SSH subprocess as a Transport.
//!
//! Spawns `ssh [user@]host [options] <command>` and provides
//! read/write access to the remote command's stdin/stdout.
//!
//! Used for:
//! - Native prsync over SSH: `ssh host prsync --server ...`
//! - Rsync compat fallback: `ssh host rsync --server ...`
//!
//! # Protocol
//!
//! The SSH transport is a plain bidirectional byte stream (the
//! remote command's stdio). The prsync frame codec operates on
//! top of this stream, exactly as it does over TCP/TLS.

use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use anyhow::{Context, Result};

use crate::transfer::transport::Transport;

/// SSH transport wrapping a child process.
///
/// Provides `Read` from the remote command's stdout and `Write` to
/// its stdin. The remote command is typically `prsync --server` or
/// `rsync --server`.
pub struct SshTransport {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    peer: String,
    closed: bool,
}

impl SshTransport {
    /// Connect to a remote host via SSH and spawn a command.
    ///
    /// The command is typically one of:
    /// - `prsync --server` for native mode
    /// - `rsync --server` for compat mode
    ///
    /// # Arguments
    ///
    /// * `host` - Host in `[user@]host` or `[user@]host:port` format.
    /// * `remote_cmd` - The command to run on the remote side (e.g. `prsync --server`).
    /// * `args` - Extra arguments to pass to the remote command.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use prsync::transfer::transport::ssh::SshTransport;
    ///
    /// fn example() -> anyhow::Result<()> {
    ///     let transport = SshTransport::connect(
    ///         "server.example.com",
    ///         "prsync",
    ///         &["--server", "--sender", "/path/to/file"],
    ///     )?;
    ///     Ok(())
    /// }
    /// ```
    pub fn connect(
        host: &str,
        remote_cmd: &str,
        args: &[&str],
    ) -> Result<Self> {
        let (ssh_host, port) = parse_ssh_host(host);

        let mut ssh = Command::new("ssh");

        // Add port if specified
        if let Some(p) = port {
            ssh.arg("-p").arg(p.to_string());
        }

        // Construct remote command string
        let mut remote = remote_cmd.to_string();
        for arg in args {
            remote.push(' ');
            remote.push_str(arg);
        }

        ssh.arg(&ssh_host)
            .arg(&remote)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit()); // forward SSH stderr to user

        let mut child = ssh
            .spawn()
            .with_context(|| format!("failed to spawn ssh: {} {}", ssh_host, remote))?;

        // ── Quick health check: did the remote command exit immediately? ──
        // The remote command (prsync --server --daemon) may fail to start
        // if the binary is missing, doesn't support the flags, or errors
        // during argument parsing.  In that case the SSH child exits right
        // away with a non-zero status.  We detect this by waiting a short
        // time and checking if the child has already exited.
        //
        // This avoids the confusing scenario where the caller writes a
        // Hello frame only to get BrokenPipe because nobody is listening.
        std::thread::sleep(std::time::Duration::from_millis(50));
        match child.try_wait() {
            Ok(Some(status)) => {
                // Child exited immediately => remote command failed.
                // Kill the process group to clean up, then bail.
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!(
                    "remote command exited with {status} — is prsync installed \
                     and compatible on the remote host?"
                );
            }
            Ok(None) => {
                // Still running — good.
            }
            Err(e) => {
                // try_wait error — not expected, log and proceed
                eprintln!("prsync: warning: ssh try_wait: {e}");
            }
        }

        let stdin = child
            .stdin
            .take()
            .context("failed to capture ssh stdin")?;
        let stdout = child
            .stdout
            .take()
            .context("failed to capture ssh stdout")?;

        let peer = format!("ssh:{}", ssh_host);

        Ok(Self {
            child,
            stdin,
            stdout,
            peer,
            closed: false,
        })
    }

    /// Check if the remote side has closed the connection.
    pub fn is_closed(&self) -> bool {
        self.closed
    }
}

impl Read for SshTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stdout.read(buf)
    }
}

impl Write for SshTransport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stdin.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stdin.flush()
    }
}

impl Transport for SshTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;

        // Flush stdin to ensure all data is sent before signalling EOF.
        // The stdin pipe will be closed when SshTransport is dropped,
        // which signals the remote process that no more data is coming.
        let _ = self.stdin.flush();

        // Wait for the child to exit gracefully
        let status = self
            .child
            .wait()
            .context("failed to wait for ssh child")?;

        if !status.success() {
            // Non-zero exit is common for rsync --server when transfer
            // completes (rsync --server exits 0 on success, non-zero on
            // error). For prsync --server, we expect exit 0.
            // Log but don't fail — the important thing is the transfer.
            eprintln!("ssh child exited with: {}", status);
        }

        Ok(())
    }
}

impl Drop for SshTransport {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }
    }
}

/// Parse an SSH host string into (host, optional_port).
///
/// Supports formats:
/// - `host` → ("host", None)
/// - `user@host` → ("user@host", None)
/// - `host:port` → ("host", Some(port))
/// - `user@host:port` → ("user@host", Some(port))
/// - `[::1]` → ("[::1]", None)
/// - `[::1]:port` → ("[::1]", Some(port))
fn parse_ssh_host(host: &str) -> (String, Option<u16>) {
    // Check for IPv6 bracket notation: [...]:port
    if host.starts_with('[') {
        // Find the closing bracket
        if let Some(bracket_end) = host.find(']') {
            let after_bracket = &host[bracket_end + 1..];
            if let Some(colon_pos) = after_bracket.strip_prefix(':') {
                if !colon_pos.is_empty() && colon_pos.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(port) = colon_pos.parse::<u16>() {
                        let host_part = &host[..bracket_end + 1];
                        return (host_part.to_string(), Some(port));
                    }
                }
            }
            return (host[..bracket_end + 1].to_string(), None);
        }
        // Malformed bracket — treat as plain string
        return (host.to_string(), None);
    }

    // Plain host (not bracketed IPv6). Check for port after last colon.
    // But only if the string doesn't look like IPv6 (has multiple colons).
    if let Some(colon_pos) = host.rfind(':') {
        let after_colon = &host[colon_pos + 1..];
        // If there are colons before this position, it's likely IPv6 without brackets
        let colons_before = host[..colon_pos].chars().filter(|&c| c == ':').count();
        if colons_before > 0 {
            // Multiple colons → bare IPv6 address, no port
            return (host.to_string(), None);
        }
        if !after_colon.is_empty() && after_colon.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(port) = after_colon.parse::<u16>() {
                let host_part = &host[..colon_pos];
                return (host_part.to_string(), Some(port));
            }
        }
    }
    (host.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ssh_host_simple() {
        let (h, p) = parse_ssh_host("example.com");
        assert_eq!(h, "example.com");
        assert!(p.is_none());
    }

    #[test]
    fn test_parse_ssh_host_with_user() {
        let (h, p) = parse_ssh_host("user@example.com");
        assert_eq!(h, "user@example.com");
        assert!(p.is_none());
    }

    #[test]
    fn test_parse_ssh_host_with_port() {
        let (h, p) = parse_ssh_host("example.com:2222");
        assert_eq!(h, "example.com");
        assert_eq!(p, Some(2222));
    }

    #[test]
    fn test_parse_ssh_host_user_port() {
        let (h, p) = parse_ssh_host("user@example.com:8731");
        assert_eq!(h, "user@example.com");
        assert_eq!(p, Some(8731));
    }

    #[test]
    fn test_parse_ssh_host_ipv6_no_port() {
        let (h, p) = parse_ssh_host("::1");
        // Bare IPv6 with multiple colons — no port
        assert_eq!(h, "::1", "bare IPv6 should be preserved as host");
        assert!(p.is_none());
    }

    #[test]
    fn test_parse_ssh_host_ipv6_brackets() {
        let (h, p) = parse_ssh_host("[::1]");
        assert_eq!(h, "[::1]");
        assert!(p.is_none());
    }

    #[test]
    fn test_parse_ssh_host_ipv6_brackets_port() {
        let (h, p) = parse_ssh_host("[::1]:8731");
        assert_eq!(h, "[::1]");
        assert_eq!(p, Some(8731));
    }
}
