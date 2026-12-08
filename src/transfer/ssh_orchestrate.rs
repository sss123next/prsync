//! SSH orchestration — start/stop remote prsync daemons via SSH.
//!
//! # Why orchestrate, not tunnel?
//!
//! Traditional rsync-over-SSH pipes the entire protocol through `ssh`,
//! which adds encryption latency and CPU overhead — especially harmful
//! on fast LAN links (10 GbE+).
//!
//! Instead, we use SSH **only** to bootstrap:
//!
//! 1. Connect via SSH and start `prsync --daemon` on the remote host.
//! 2. The daemon binds to a port and prints `PRSYNC_PORT: <N>` to stdout.
//! 3. We parse the port, then connect via **native** TCP (LAN) or TLS (WAN),
//!    bypassing SSH entirely for the data path.
//! 4. When the transfer completes, we kill the SSH child, which terminates
//!    the daemon as a side effect.
//!
//! If anything fails (SSH unavailable, daemon binary missing, port cannot
//! be bound), the orchestrator returns an error; the caller may fall back
//! to SSH-tunnel transport ([`SshTransport`]).

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result};

use crate::transfer::transport::Transport;

/// Handle for a remote prsync daemon started via SSH.
///
/// Keeps the SSH child process alive for the duration of the transfer.
/// Dropping the handle kills the SSH process, which terminates the
/// daemon on the remote side.
pub struct SshOrchestrator {
    /// The SSH child process (kept alive).
    child: Option<Child>,
    /// Parsed daemon listening port.
    daemon_port: u16,
    /// Remote host address.
    host: String,
    /// SSH user@host string (for display / reconnect).
    #[allow(dead_code)]
    host_full: String,
    /// Whether we've been explicitly stopped.
    stopped: bool,
}

impl SshOrchestrator {
    /// Start a prsync daemon on the remote host via SSH.
    ///
    /// Spawns `ssh <host_full> prsync --daemon --listen 0.0.0.0:<port_hint> [--dest <path>]`,
    /// waits for the `PRSYNC_PORT: <N>` line on stdout, and returns a handle.
    ///
    /// If `port_hint` is 0, the OS assigns a free port.
    /// If `dest` is `Some(path)`, the daemon uses it as the destination root
    /// for received files. Otherwise the daemon defaults to the remote CWD.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - SSH cannot be spawned
    /// - The remote `prsync` binary is not found
    /// - The daemon fails to bind (port in use, permissions, …)
    /// - The port line is not received within the timeout
    pub fn start(host_full: &str, port_hint: u16, dest: Option<&str>) -> Result<Self> {
        let listen_addr = format!("0.0.0.0:{port_hint}");

        let mut ssh = Command::new("ssh");
        ssh.arg(host_full)
            .arg("prsync")
            .arg("--daemon")
            .arg("--oneshot")
            .arg("--listen")
            .arg(&listen_addr);

        // Pass destination path to the remote daemon so it knows where
        // to write received files. Without --dest, the daemon uses CWD.
        if let Some(dest_path) = dest {
            ssh.arg("--dest");
            ssh.arg(dest_path);
        }

        ssh.stdin(Stdio::null()) // we don't send data via SSH
            .stdout(Stdio::piped()) // capture PRSYNC_PORT line
            .stderr(Stdio::inherit()); // let user see daemon errors

        let mut child = ssh
            .spawn()
            .with_context(|| format!("failed to spawn ssh {host_full}"))?;

        let stdout = child
            .stdout
            .take()
            .context("failed to capture ssh stdout")?;

        // Read the PRSYNC_PORT line from the daemon's stdout.
        // The daemon prints this immediately after binding.
        let daemon_port = match read_port_line(stdout, host_full) {
            Ok(port) => port,
            Err(e) => {
                // Kill the child on failure
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };

        Ok(Self {
            child: Some(child),
            daemon_port,
            host: extract_host(host_full),
            host_full: host_full.to_string(),
            stopped: false,
        })
    }

    /// The port the remote daemon is listening on.
    pub fn port(&self) -> u16 {
        self.daemon_port
    }

    /// The remote host address (without user prefix).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Build a native transport connected to the remote daemon.
    ///
    /// Chooses TCP for local networks (192.168.x, 10.x, …) and TLS for
    /// WAN, unless overridden by explicit `--tls` / `--quic` flags.
    ///
    /// The returned transport is ready to send/receive prsync frames.
    pub fn connect_transport(
        &self,
        use_tls: Option<bool>,
        socket_buf_size: usize,
    ) -> Result<Box<dyn Transport>> {
        match use_tls {
            Some(true) => {
                // QUIC
                let quic_cfg = crate::transfer::transport::quic::QuicConfig::default();
                let transport = crate::transfer::transport::quic::QuicTransport::connect(
                    &self.host,
                    self.daemon_port,
                    None,
                    &quic_cfg,
                )
                .context("failed to connect QUIC to orchestrated daemon")?;
                Ok(Box::new(transport))
            }
            Some(false) => {
                // TLS
                let transport = crate::transfer::transport::tls::TlsTransport::connect(
                    &self.host,
                    self.daemon_port,
                    None,
                )
                .context("failed to connect TLS to orchestrated daemon")?;
                Ok(Box::new(transport))
            }
            None => {
                // TCP
                let transport = crate::transfer::transport::tcp::TcpTransport::connect(
                    &self.host,
                    self.daemon_port,
                    socket_buf_size,
                )
                .context("failed to connect TCP to orchestrated daemon")?;
                Ok(Box::new(transport))
            }
        }
    }

    /// Stop the remote daemon by killing the SSH child.
    ///
    /// Safe to call multiple times; subsequent calls are no-ops.
    pub fn stop(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;

        if let Some(mut child) = self.child.take() {
            // Kill the SSH process — the remote daemon dies with it
            // (SIGHUP propagates because it's the foreground process).
            let _ = child.kill();
            child
                .wait()
                .context("failed to wait for ssh child after kill")?;
        }

        Ok(())
    }
}

impl Drop for SshOrchestrator {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.stop();
        }
    }
}

// ── Helpers ─────────────────────────────────────────────────────

/// Read the `PRSYNC_PORT: N` line from the daemon's stdout.
fn read_port_line<R: Read>(reader: R, host: &str) -> Result<u16> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();

    // Try to read lines with a timeout-like approach: keep reading
    // until we get the PRSYNC_PORT line. If we hit EOF, the daemon
    // probably failed to start.
    loop {
        line.clear();
        let bytes_read = buf_reader
            .read_line(&mut line)
            .context("failed to read from ssh stdout")?;

        if bytes_read == 0 {
            // EOF — daemon probably exited without printing port
            anyhow::bail!(
                "remote prsync daemon on {host} exited without reporting port \
                 (is prsync installed on the remote host?)"
            );
        }

        let trimmed = line.trim();
        if let Some(port_str) = trimmed.strip_prefix("PRSYNC_PORT:") {
            let port: u16 = port_str
                .trim()
                .parse()
                .with_context(|| format!("invalid PRSYNC_PORT value: {port_str:?}"))?;
            return Ok(port);
        }
        // Ignore other lines (log output, SSH warnings, etc.)
    }
}

/// Extract the bare host from a `[user@]host[:port]` string.
fn extract_host(host_full: &str) -> String {
    // Strip user@ prefix
    let without_user = if let Some(at_pos) = host_full.rfind('@') {
        &host_full[at_pos + 1..]
    } else {
        host_full
    };

    // Strip port suffix for IPv4
    if !without_user.starts_with('[') {
        if let Some(colon_pos) = without_user.rfind(':') {
            // Check if it looks like a port (all digits after colon)
            let after = &without_user[colon_pos + 1..];
            if after.chars().all(|c| c.is_ascii_digit()) {
                return without_user[..colon_pos].to_string();
            }
        }
    }

    without_user.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_host_simple() {
        assert_eq!(extract_host("server.example.com"), "server.example.com");
    }

    #[test]
    fn test_extract_host_with_user() {
        assert_eq!(
            extract_host("alice@server.example.com"),
            "server.example.com"
        );
    }

    #[test]
    fn test_extract_host_with_port() {
        assert_eq!(
            extract_host("server.example.com:2222"),
            "server.example.com"
        );
    }

    #[test]
    fn test_extract_host_user_port() {
        assert_eq!(extract_host("alice@host:8731"), "host");
    }

    #[test]
    fn test_extract_host_ipv6() {
        assert_eq!(extract_host("[::1]"), "[::1]");
    }

    #[test]
    fn test_extract_host_ipv6_with_user() {
        assert_eq!(extract_host("user@[::1]"), "[::1]");
    }

    #[test]
    fn test_extract_host_ipv4() {
        assert_eq!(extract_host("192.168.1.100"), "192.168.1.100");
    }
}
