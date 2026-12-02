//! URL/path parsing for prsync targets.
//!
//! Supported forms:
//!
//! | Form | Scheme | Behaviour |
//! |------|--------|-----------|
//! | `prsync://[user@]host[:port]/path` | `Prsync` | Native protocol (TCP for LAN, TLS for WAN). No SSH. |
//! | `rsync://[user@]host[:port]/module[/path]` | `Rsync` | Rsync-compat mode. Forwarded to `--rsync-compat`. |
//! | `[user@]host:[path]` | `SshOrchestrated` | SSH to start daemon, then native protocol. Fallback to SSH tunnel on error. |
//! | `/absolute/path` or `relative/path` | `Local` | Local filesystem operation. |

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::str::FromStr;

/// How a parsed target should be handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteScheme {
    /// `prsync://` — native protocol (TCP/TLS), no SSH orchestration.
    Prsync,
    /// `rsync://` — rsync compatibility mode.
    Rsync,
    /// `[user@]host:path` — SSH orchestration → native protocol.
    SshOrchestrated,
}

/// Structured representation of a parsed prsync target.
#[derive(Debug, Clone)]
pub struct ParsedUrl {
    /// How this target should be handled.
    pub scheme: RemoteScheme,
    /// Optional SSH user (e.g. `user@host`).
    pub user: Option<String>,
    /// Remote hostname or IP address.
    pub host: String,
    /// TCP port for native protocol (defaults to 8731).
    pub port: u16,
    /// Remote path (may be `/` if not specified).
    pub path: String,
    /// The raw original string (for display / error messages).
    pub raw: String,
}

/// Parse a source/destination string into a structured target.
///
/// Returns `None` for local paths that don't match any remote pattern.
pub fn parse_target(s: &str, default_port: u16) -> Option<ParsedUrl> {
    let raw = s.to_string();
    let s = s.trim();

    // ── Empty string ───────────────────────────────────────────
    if s.is_empty() {
        return None;
    }

    // ── prsync:// scheme ───────────────────────────────────────
    if let Some(rest) = s.strip_prefix("prsync://") {
        let (user, host, port, path) = parse_authority_path(rest, default_port);
        return Some(ParsedUrl {
            scheme: RemoteScheme::Prsync,
            user,
            host,
            port,
            path,
            raw,
        });
    }

    // ── rsync:// scheme ────────────────────────────────────────
    if let Some(rest) = s.strip_prefix("rsync://") {
        let (user, host, port, path) = parse_authority_path(rest, 873);
        return Some(ParsedUrl {
            scheme: RemoteScheme::Rsync,
            user,
            host,
            port,
            path,
            raw,
        });
    }

    // ── [user@]host:path (traditional rsync-style remote) ──────
    // Handle IPv6 bracket notation first to avoid confusing colons
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(bracket_end) = rest.find(']') {
            let after_bracket = &rest[bracket_end + 1..];

            // Must be followed by a colon (host:path)
            if after_bracket.starts_with(':') {
                let host = format!("[{}]", &rest[..bracket_end]);
                let path = &after_bracket[1..]; // skip ':'
                return Some(ParsedUrl {
                    scheme: RemoteScheme::SshOrchestrated,
                    user: None,
                    host,
                    port: default_port,
                    path: path.to_string(),
                    raw,
                });
            }
            // No colon after bracket — might be local path like [file].txt
            return None;
        }
    }

    // ── [user@]host:path (non-bracketed) ───────────────────────
    // Check if it looks like a remote path: colon before any slash,
    // and the part before the colon looks like a host.
    //
    // NOTE: IPv6 addresses in brackets like [::1] are handled above.
    // But user@[::1]:/path still comes through here — the opening
    // bracket is not at position 0 due to the user prefix. We detect
    // this by checking if the host_part contains a '[' (unclosed bracket)
    // and skip such paths (they'll be handled by the bracketed logic
    // or return None).
    if let Some(colon_pos) = s.find(':') {
        // If the string before this colon contains an unclosed '[',
        // then this colon is inside brackets — skip (IPv6 without
        // proper bracketing at start).
        let before_colon = &s[..colon_pos];
        if before_colon.contains('[') && !before_colon.ends_with(']') {
            // First colon is inside brackets — look for the real colon after ']'
            if let Some(bracket_end) = s.rfind(']') {
                let after_bracket = &s[bracket_end + 1..];
                if let Some(real_colon) = after_bracket.find(':') {
                    let real_colon_pos = bracket_end + 1 + real_colon;
                    let host_str = &s[..=bracket_end];
                    let path_str = &s[real_colon_pos + 1..];

                    // Extract user from host_str if present
                    let (user, host) = if let Some(at_pos) = host_str.rfind('@') {
                        (Some(host_str[..at_pos].to_string()), host_str[at_pos + 1..].to_string())
                    } else {
                        (None, host_str.to_string())
                    };

                    return Some(ParsedUrl {
                        scheme: RemoteScheme::SshOrchestrated,
                        user,
                        host,
                        port: default_port,
                        path: path_str.to_string(),
                        raw,
                    });
                }
            }
            // Malformed brackets — fall through
        }
        // Colon must be before any `/`
        let first_slash = s.find(|c: char| c == '/' || c == '\\');
        if let Some(slash_pos) = first_slash {
            if colon_pos > slash_pos {
                return None; // colon after first path separator → local path
            }
        }

        // Colon at position 0 or 1 with single letter = Windows drive, not remote
        if colon_pos == 0 {
            return None;
        }
        if colon_pos == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
            return None; // C: style Windows drive
        }

        let host_part = &s[..colon_pos];
        let path_part = &s[colon_pos + 1..];

        if host_part.is_empty() {
            return None;
        }
        // Host part must not contain path separators
        if host_part.contains('/') || host_part.contains('\\') {
            return None;
        }

        // Split user@host
        let (user, host_only) = if let Some(at_pos) = host_part.rfind('@') {
            let user = &host_part[..at_pos];
            let host = &host_part[at_pos + 1..];
            if user.is_empty() || host.is_empty() {
                return None;
            }
            (Some(user.to_string()), host.to_string())
        } else {
            (None, host_part.to_string())
        };

        return Some(ParsedUrl {
            scheme: RemoteScheme::SshOrchestrated,
            user,
            host: host_only,
            port: default_port,
            path: path_part.to_string(),
            raw,
        });
    }

    // ── Local path (no remote pattern detected) ────────────────
    None
}

/// Parse the authority+path part of a `prsync://` or `rsync://` URL.
///
/// Format: `[user@]host[:port][/path]`
///
/// Returns (user, host, port, path).
fn parse_authority_path(rest: &str, default_port: u16) -> (Option<String>, String, u16, String) {
    // Split user@host part
    let (user, host_with_port) = if let Some(at_pos) = rest.rfind('@') {
        let user = &rest[..at_pos];
        let host_part = &rest[at_pos + 1..];
        if user.is_empty() {
            (None, host_part)
        } else {
            (Some(user.to_string()), host_part)
        }
    } else {
        (None, rest)
    };

    // Split host:port/path
    let (host_str, port_str, path) = split_host_port_path(host_with_port);
    let port = port_str
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(default_port);
    let host = host_str.to_string();
    let path = if path.is_empty() {
        "/".to_string()
    } else {
        // Ensure it starts with /
        if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        }
    };

    (user, host, port, path)
}

/// Split `host[:port]/path` into (host, optional_port, path).
fn split_host_port_path(s: &str) -> (&str, Option<&str>, &str) {
    // Handle IPv6 bracket notation: [::1]:port/path
    if s.starts_with('[') {
        if let Some(bracket_end) = s.find(']') {
            let host = &s[..=bracket_end]; // includes brackets
            let after = &s[bracket_end + 1..];
            // After bracket, look for :port/path
            if let Some(rest) = after.strip_prefix(':') {
                // Split rest into port and path
                let slash_pos = rest.find('/').unwrap_or(rest.len());
                let port_str = &rest[..slash_pos];
                let path = &rest[slash_pos..];
                if port_str.is_empty() {
                    return (host, None, path);
                }
                return (host, Some(port_str), path);
            }
            // No port after brackets
            let path = after;
            return (host, None, path);
        }
        // Malformed brackets — treat as plain string
    }

    // Non-bracketed: find first `:` or `/`
    let colon_pos = s.find(':');
    let slash_pos = s.find('/');

    match (colon_pos, slash_pos) {
        // No colon, no slash → just host
        (None, None) => (s, None, ""),
        // Colon present, before or without slash → host:port[/path]
        (Some(cp), None) => {
            let host = &s[..cp];
            let port = &s[cp + 1..];
            (host, Some(port), "")
        }
        // Slash before colon → host/path, no port
        (None, Some(sp)) => (&s[..sp], None, &s[sp..]),
        // Both — colon before slash → host:port/path
        (Some(cp), Some(sp)) if cp < sp => {
            let host = &s[..cp];
            let port = &s[cp + 1..sp];
            let path = &s[sp..];
            (host, Some(port), path)
        }
        // Slash before colon → host/path, then stray colon in path
        (Some(cp), Some(sp)) if sp < cp => {
            let host = &s[..sp];
            let path = &s[sp..];
            (host, None, path)
        }
        _ => unreachable!(),
    }
}

/// Determine whether a host is on a local/private network.
///
/// Returns `true` for:
/// - `127.0.0.0/8` (loopback)
/// - `10.0.0.0/8` (RFC 1918)
/// - `172.16.0.0/12` (RFC 1918)
/// - `192.168.0.0/16` (RFC 1918)
/// - `::1/128` (IPv6 loopback)
/// - `fd00::/8` (IPv6 unique-local)
///
/// If the host is a name (not an IP), it attempts DNS resolution.
/// On resolution failure, returns `false` (assume WAN).
pub fn is_local_network(host: &str) -> bool {
    // Strip brackets for IPv6
    let clean_host = if host.starts_with('[') && host.ends_with(']') {
        &host[1..host.len() - 1]
    } else {
        host
    };

    // Try parsing as IP address first
    if let Ok(ip) = IpAddr::from_str(clean_host) {
        return ip_is_private(ip);
    }

    // Try DNS resolution — if it resolves to a private IP, we treat as local.
    // Wrap in a closure to handle the Result from ToSocketAddrs.
    let addrs = format!("{clean_host}:1")
        .to_socket_addrs()
        .ok();
    if let Some(addrs) = addrs {
        for addr in addrs {
            if ip_is_private(addr.ip()) {
                return true;
            }
        }
    }

    false
}

/// Check if an IP address is in a private/local range.
fn ip_is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || is_v4_private_range(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unicast_link_local()
                || (v6.octets()[0] == 0xfd) // Unique-Local Address (ULA)
        }
    }
}

/// Additional private-range check beyond std's `is_private()`.
///
/// `std::net::Ipv4Addr::is_private()` covers 10/8, 172.16/12, 192.168/16.
/// We also check 100.64.0.0/10 (Carrier-Grade NAT / CGNAT) as "local-ish".
fn is_v4_private_range(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    // 100.64.0.0/10 (CGNAT)
    if octets[0] == 100 && (octets[1] & 0xc0) == 0x40 {
        return true;
    }
    false
}

/// Build a human-friendly display string for a remote target.
pub fn format_target(url: &ParsedUrl) -> String {
    let scheme = match url.scheme {
        RemoteScheme::Prsync => "prsync://",
        RemoteScheme::Rsync => "rsync://",
        RemoteScheme::SshOrchestrated => "",
    };

    let user_prefix = match &url.user {
        Some(u) => format!("{u}@"),
        None => String::new(),
    };

    let port_suffix = match url.scheme {
        RemoteScheme::Prsync | RemoteScheme::Rsync if url.port != 8731 && url.port != 873 => {
            format!(":{}", url.port)
        }
        _ => String::new(),
    };

    match url.scheme {
        RemoteScheme::SshOrchestrated => {
            format!("{user_prefix}{}:{}", url.host, url.path)
        }
        _ => {
            format!("{scheme}{user_prefix}{}{port_suffix}{}", url.host, url.path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── prsync:// ──────────────────────────────────────────────

    #[test]
    fn test_prsync_simple() {
        let p = parse_target("prsync://server/path/to/file", 8731).unwrap();
        assert_eq!(p.scheme, RemoteScheme::Prsync);
        assert!(p.user.is_none());
        assert_eq!(p.host, "server");
        assert_eq!(p.port, 8731);
        assert_eq!(p.path, "/path/to/file");
    }

    #[test]
    fn test_prsync_with_port() {
        let p = parse_target("prsync://server:9090/path", 8731).unwrap();
        assert_eq!(p.host, "server");
        assert_eq!(p.port, 9090);
        assert_eq!(p.path, "/path");
    }

    #[test]
    fn test_prsync_no_path() {
        let p = parse_target("prsync://server", 8731).unwrap();
        assert_eq!(p.path, "/");
    }

    #[test]
    fn test_prsync_user() {
        let p = parse_target("prsync://alice@server/data", 8731).unwrap();
        assert_eq!(p.user.as_deref(), Some("alice"));
        assert_eq!(p.host, "server");
    }

    #[test]
    fn test_prsync_user_port() {
        let p = parse_target("prsync://alice@server:2222/data", 8731).unwrap();
        assert_eq!(p.user.as_deref(), Some("alice"));
        assert_eq!(p.host, "server");
        assert_eq!(p.port, 2222);
    }

    #[test]
    fn test_prsync_ipv6() {
        let p = parse_target("prsync://[::1]/path", 8731).unwrap();
        assert_eq!(p.host, "[::1]");
        assert_eq!(p.port, 8731);
        assert_eq!(p.path, "/path");
    }

    #[test]
    fn test_prsync_ipv6_port() {
        let p = parse_target("prsync://[::1]:9999/path", 8731).unwrap();
        assert_eq!(p.host, "[::1]");
        assert_eq!(p.port, 9999);
    }

    // ── rsync:// ───────────────────────────────────────────────

    #[test]
    fn test_rsync_simple() {
        let p = parse_target("rsync://host/module/path", 873).unwrap();
        assert_eq!(p.scheme, RemoteScheme::Rsync);
        assert_eq!(p.host, "host");
        assert_eq!(p.port, 873);
        assert_eq!(p.path, "/module/path");
    }

    #[test]
    fn test_rsync_no_path() {
        let p = parse_target("rsync://host/module", 873).unwrap();
        assert_eq!(p.path, "/module"); // module is the path
    }

    #[test]
    fn test_rsync_port() {
        let p = parse_target("rsync://host:1873/backup", 873).unwrap();
        assert_eq!(p.port, 1873);
    }

    #[test]
    fn test_rsync_user() {
        let p = parse_target("rsync://user@host/module", 873).unwrap();
        assert_eq!(p.user.as_deref(), Some("user"));
    }

    // ── SshOrchestrated (traditional rsync-style) ──────────────

    #[test]
    fn test_ssh_orch_simple() {
        let p = parse_target("host:/path/to/file", 8731).unwrap();
        assert_eq!(p.scheme, RemoteScheme::SshOrchestrated);
        assert!(p.user.is_none());
        assert_eq!(p.host, "host");
        assert_eq!(p.path, "/path/to/file");
    }

    #[test]
    fn test_ssh_orch_user() {
        let p = parse_target("user@host:/data", 8731).unwrap();
        assert_eq!(p.user.as_deref(), Some("user"));
        assert_eq!(p.host, "host");
        assert_eq!(p.path, "/data");
    }

    #[test]
    fn test_ssh_orch_relative_path() {
        let p = parse_target("server:relative/path", 8731).unwrap();
        assert_eq!(p.path, "relative/path");
    }

    #[test]
    fn test_ssh_orch_ipv4() {
        let p = parse_target("192.168.1.100:/share", 8731).unwrap();
        assert_eq!(p.host, "192.168.1.100");
        assert_eq!(p.path, "/share");
    }

    #[test]
    fn test_ssh_orch_ipv6() {
        // IPv6 with brackets in SSH style
        let p = parse_target("[::1]:/path", 8731).unwrap();
        assert_eq!(p.host, "[::1]");
        assert_eq!(p.path, "/path");
    }

    #[test]
    fn test_ssh_orch_ipv6_user() {
        let p = parse_target("user@[::1]:/data", 8731).unwrap();
        assert_eq!(p.user.as_deref(), Some("user"));
        assert_eq!(p.host, "[::1]");
        assert_eq!(p.path, "/data");
    }

    #[test]
    fn test_ssh_orch_ipv6_world() {
        let p = parse_target("[2001:db8::1]:/backup", 8731).unwrap();
        assert_eq!(p.host, "[2001:db8::1]");
        assert_eq!(p.path, "/backup");
    }

    // ── Local paths (should NOT match) ─────────────────────────

    #[test]
    fn test_local_absolute() {
        assert!(parse_target("/local/path", 8731).is_none());
    }

    #[test]
    fn test_local_relative() {
        assert!(parse_target("relative/path", 8731).is_none());
    }

    #[test]
    fn test_local_windows() {
        assert!(parse_target("C:\\Users\\file.txt", 8731).is_none());
    }

    #[test]
    fn test_local_no_colon() {
        assert!(parse_target("host", 8731).is_none());
    }

    #[test]
    fn test_local_empty() {
        assert!(parse_target("", 8731).is_none());
    }

    // ── is_local_network ───────────────────────────────────────

    #[test]
    fn test_local_network_loopback() {
        assert!(is_local_network("127.0.0.1"));
        assert!(is_local_network("::1"));
        assert!(is_local_network("[::1]"));
    }

    #[test]
    fn test_local_network_private() {
        assert!(is_local_network("192.168.1.1"));
        assert!(is_local_network("10.0.0.5"));
        assert!(is_local_network("172.16.0.1"));
        assert!(is_local_network("172.31.255.255"));
    }

    #[test]
    fn test_local_network_cgnat() {
        assert!(is_local_network("100.64.0.1"));
        assert!(is_local_network("100.127.255.255"));
    }

    #[test]
    fn test_local_network_public() {
        assert!(!is_local_network("8.8.8.8"));
        assert!(!is_local_network("1.1.1.1"));
        assert!(!is_local_network("203.0.113.1"));
    }

    #[test]
    fn test_local_network_hostname() {
        // localhost should always resolve
        assert!(is_local_network("localhost"));
    }

    // ── format_target ──────────────────────────────────────────

    #[test]
    fn test_format_prsync() {
        let p = parse_target("prsync://host/path", 8731).unwrap();
        assert_eq!(format_target(&p), "prsync://host/path");
    }

    #[test]
    fn test_format_ssh_orch() {
        let p = parse_target("user@host:/path", 8731).unwrap();
        assert_eq!(format_target(&p), "user@host:/path");
    }
}
