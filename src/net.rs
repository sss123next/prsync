//! Network interface utilities — MTU detection.
//!
//! Reads interface MTU from `sysfs` (`/sys/class/net/<iface>/mtu`).
//! No extra dependencies beyond `libc` already in Cargo.toml.
//!
//! # Usage
//!
//! ```ignore
//! let mtu = detect_interface_mtu("127.0.0.1:1", 1500); // loopback
//! let mtu = detect_interface_mtu("1.1.1.1:443", 1500); // internet
//! ```

use std::net::UdpSocket;

// ── Public API ──────────────────────────────────────────────────

/// Detect the MTU of the interface used to reach `dst`.
///
/// Strategy (tried in order):
/// 1. `ip -o link show <iface>` with default-route interface
/// 2. Fallback to `fallback`
///
/// Returns `u32` because loopback MTU (65536) exceeds `u16::MAX`.
pub fn detect_interface_mtu(dst: &str, fallback: u16) -> u16 {
    let iface = match resolve_interface(dst) {
        Some(name) => name,
        None => return fallback,
    };
    ip_link_mtu(&iface).unwrap_or(fallback)
}

/// Convenience wrapper that optionally logs the result.
pub fn detect_mtu(dst: &str, fallback: u16, verbose: bool) -> u16 {
    let mtu = detect_interface_mtu(dst, fallback);
    if verbose {
        eprintln!("prsync: MTU for {dst} = {mtu} (fallback {fallback})");
    }
    mtu
}

/// Read MTU of a specific interface by name (e.g. `"lo"`, `"eth0"`, `"br0"`).
pub fn interface_mtu(iface: &str) -> Option<u16> {
    ip_link_mtu(iface)
}

// ── Internal helpers ─────────────────────────────────────────────

/// Determine the egress interface name for a destination.
fn resolve_interface(dst: &str) -> Option<String> {
    // Fast path: loopback destination → always "lo"
    if dst.starts_with("127.")
        || dst.starts_with("localhost")
        || dst.starts_with("[::1]")
        || dst == "::1"
    {
        return Some("lo".to_string());
    }

    // Try to resolve via connected UDP socket
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(dst).ok()?;
    let local = socket.local_addr().ok()?;

    // If local is loopback, use "lo"
    if local.ip().is_loopback() {
        return Some("lo".to_string());
    }

    // Default route interface from /proc/net/route
    default_route_interface().or_else(fallback_interfaces)
}

/// Find the default route interface from `/proc/net/route`.
fn default_route_interface() -> Option<String> {
    let content = std::fs::read_to_string("/proc/net/route").ok()?;
    for line in content.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        let dest = fields.get(1)?;
        if *dest == "00000000" {
            let iface = fields.first()?;
            if !iface.is_empty() {
                return Some((*iface).to_string());
            }
        }
    }
    None
}

/// Read MTU directly from sysfs (`/sys/class/net/<iface>/mtu`).
///
/// Unlike `ip_link_mtu`, this does not spawn a subprocess — it reads
/// a sysfs file directly.  Returns `u32` because loopback MTU (65536)
/// exceeds `u16::MAX`.
#[allow(dead_code)]
fn read_sysfs_mtu(iface: &str) -> Option<u32> {
    let path = format!("/sys/class/net/{iface}/mtu");
    let content = std::fs::read_to_string(&path).ok()?;
    content.trim().parse().ok()
}

/// Parse MTU from `ip -o link show <iface>` output.
///
/// Output format: `1: lo: <LOOPBACK,...> mtu 65536 qdisc ...`
/// Note: loopback MTU (65536) exceeds `u16::MAX`, so we parse as `u32`
/// and clamp to `u16::MAX` (65535) for storage.
fn ip_link_mtu(iface: &str) -> Option<u16> {
    let output = std::process::Command::new("ip")
        .args(["-o", "link", "show", iface])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let mtu_tag = " mtu ";
    stdout.find(mtu_tag).and_then(|pos| {
        let after = &stdout[pos + mtu_tag.len()..];
        let token = after.split_whitespace().next()?;
        // Parse as u32 first (loopback MTU can be 65536) then clamp
        let mtu: u32 = token.parse().ok()?;
        Some(mtu.min(u16::MAX as u32) as u16)
    })
}

/// Fallback: return the first well-known interface that exists.
fn fallback_interfaces() -> Option<String> {
    for name in &[
        "lo", "br0", "br1", "eth0", "enp0s1", "enp1s0", "enp2s0", "enp3s0", "enp4s0", "enp5s0",
        "enp6s0", "enp7s0",
    ] {
        let out = std::process::Command::new("ip")
            .args(["-o", "link", "show", name])
            .output()
            .ok();
        if let Some(out) = out {
            if out.status.success() {
                return Some(name.to_string());
            }
        }
    }
    None
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_loopback_mtu() {
        // Skip if sysfs is not available (sandbox/container).
        if !std::path::Path::new("/sys/class/net/lo/mtu").exists() {
            return;
        }
        let mtu = read_sysfs_mtu("lo");
        assert!(mtu.is_some(), "failed to read loopback MTU");
        assert!(
            mtu.unwrap() >= 65536,
            "loopback MTU >= 65536, got {}",
            mtu.unwrap()
        );
    }

    #[test]
    fn test_detect_loopback() {
        let mtu = detect_interface_mtu("127.0.0.1:1", 1500);
        // detect_interface_mtu clamps to u16::MAX (65535), so loopback
        // (65536) is reported as 65535.  We at least check it's a
        // reasonable value (well above the internet MTU of 1500).
        assert!(mtu >= 1500, "loopback MTU via detect: {mtu}");
    }
}
