//! Native CLI argument parsing using clap.
//!
//! Phase 0 provides a minimal set of options mirroring rsync's core
//! flags. Extended options (network, compat, fine-grained filtering)
//! will be added in later phases.

use std::path::PathBuf;

use clap::Parser;

/// High-performance rsync-compatible file synchroniser — 10G+ LAN & local.
#[derive(Parser, Debug, Clone)]
#[command(name = "prsync", version, about, long_about = None)]
pub struct Args {
    // ── Positional arguments ────────────────────────────────────────

    /// Source path (file or directory); use `host:path` for remote source
    #[arg(value_name = "SOURCE")]
    pub source: String,

    /// Destination path (file or directory); use `host:path` for remote dest
    #[arg(value_name = "DEST")]
    pub dest: String,

    // ── Behaviour flags ─────────────────────────────────────────────

    /// Archive mode: -rlptgoD (recursive, links, perms, times, group,
    /// owner, devices). Equivalent to -rlptgoD.
    #[arg(short = 'a', long)]
    pub archive: bool,

    /// Recurse into directories
    #[arg(short = 'r', long)]
    pub recursive: bool,

    /// Verbose output
    #[arg(short = 'v', long)]
    pub verbose: bool,

    /// Compress data during transfer
    #[arg(short = 'z', long)]
    pub compress: bool,

    /// Preserve modification times
    #[arg(short = 't', long)]
    pub times: bool,

    /// Delete extraneous files from destination directories
    #[arg(long)]
    pub delete: bool,

    /// Show progress during transfer
    #[arg(short = 'P', long)]
    pub progress: bool,

    /// Perform a trial run with no changes made
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Output numbers in human-readable format
    #[arg(long = "human-readable")]
    pub human_readable: bool,

    /// Print file-change summary
    #[arg(short = 'i', long = "itemize-changes")]
    pub itemize_changes: bool,

    /// Output statistics at the end
    #[arg(long)]
    pub stats: bool,

    // ── Filter rules ───────────────────────────────────────────────

    /// Exclude files matching PATTERN
    #[arg(long, conflicts_with = "rsync_compat")]
    pub exclude: Vec<String>,

    /// Don't exclude files matching PATTERN
    #[arg(long)]
    pub include: Vec<String>,

    // ── Advanced options ────────────────────────────────────────────

    /// Enable rsync-compatible mode
    #[arg(long)]
    pub rsync_compat: bool,

    /// Run in daemon/server mode (listen for incoming connections)
    #[arg(long)]
    pub daemon: bool,

    /// Listen address for daemon mode (default: 0.0.0.0:8731)
    #[arg(long, default_value = "0.0.0.0:8731")]
    pub listen: String,

    /// Enable TLS for native protocol (default: plain TCP for max speed)
    #[arg(long)]
    pub tls: bool,

    /// Use QUIC transport (UDP, always encrypted, multiplexed streams)
    #[arg(long)]
    pub quic: bool,

    /// Peer fingerprint for TOFU verification (hex string)
    #[arg(long)]
    pub fingerprint: Option<String>,

    /// Hash algorithm: xxh128, blake3 (default: xxh128 — fastest)
    #[arg(long, default_value = "xxh128")]
    pub checksum: String,

    /// Compression algorithm: zstd, lz4, zlib (default: lz4 — fastest)
    #[arg(long = "compress-choice", default_value = "lz4")]
    pub compress_choice: String,

    /// Compression level (1-19 for zstd, 1-12 for lz4, 1-9 for zlib)
    #[arg(long, default_value = "3")]
    pub compress_level: u8,

    /// Number of threads for scanning + hashing (default: CPU count)
    #[arg(long)]
    pub threads: Option<usize>,

    /// Target chunk size (e.g. "64k", "256k", "1m")
    #[arg(long = "block-size")]
    pub block_size: Option<String>,

    /// Port for native protocol (default: 8731)
    #[arg(long, default_value = "8731")]
    pub port: u16,

    // ── Network benchmark (Step 13) ───────────────────────────────

    /// Run in benchmark server mode: generate test file, listen, serve
    #[arg(long)]
    pub bench_server: bool,

    /// Run in benchmark client mode: connect to server and measure
    #[arg(long)]
    pub bench_client: Option<String>,

    /// Test file size for benchmark (e.g. "1G", "500M", "10G")
    #[arg(long, default_value = "1G")]
    pub bench_size: Option<String>,

    /// Enable compression in benchmark mode
    #[arg(long)]
    pub bench_compress: bool,

    /// Hash algorithm for benchmark: xxh128, blake3 (default: xxh128)
    #[arg(long, default_value = "xxh128")]
    pub bench_hash: String,
}

impl Args {
    /// Whether archive mode is active (sets -rlptgoD).
    #[inline]
    pub fn is_archive(&self) -> bool {
        self.archive
    }

    /// Resolve effective chunk size based on args and file size.
    pub fn effective_chunk_size(&self, file_size: u64) -> u64 {
        if let Some(ref bs) = self.block_size {
            parse_size(bs).unwrap_or_else(|| adaptive_target(file_size))
        } else {
            adaptive_target(file_size)
        }
    }

    /// Check if the source string looks like a remote path (`host:path`).
    pub fn is_remote_source(&self) -> bool {
        is_remote_path(&self.source)
    }

    /// Check if the dest string looks like a remote path (`host:path`).
    pub fn is_remote_dest(&self) -> bool {
        is_remote_path(&self.dest)
    }

    /// Parse remote source into `(host, path)`.
    pub fn remote_source(&self) -> Option<(&str, &str)> {
        parse_remote_path(&self.source)
    }

    /// Parse remote dest into `(host, path)`.
    pub fn remote_dest(&self) -> Option<(&str, &str)> {
        parse_remote_path(&self.dest)
    }

    /// Get source as `PathBuf` (for local paths only).
    pub fn source_path(&self) -> Option<PathBuf> {
        if self.is_remote_source() { None } else { Some(PathBuf::from(&self.source)) }
    }

    /// Get dest as `PathBuf` (for local paths only).
    pub fn dest_path(&self) -> Option<PathBuf> {
        if self.is_remote_dest() { None } else { Some(PathBuf::from(&self.dest)) }
    }

    /// Resolve a remote path into a hostname and path.
    /// Returns `None` if path doesn't match `[user@]host:path` pattern.
    #[must_use]
    pub fn parse_remote_path(s: &str) -> Option<(&str, &str)> {
        parse_remote_path(s)
    }
}

/// Parse a human-readable size string (e.g. "64k", "1m", "256K").
fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num_part, unit_part) = s.split_at(
        s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()),
    );
    let num: u64 = num_part.parse().ok()?;
    match unit_part.to_lowercase().as_str() {
        "" | "b" => Some(num),
        "k" | "kb" => Some(num * 1024),
        "m" | "mb" => Some(num * 1024 * 1024),
        "g" | "gb" => Some(num * 1024 * 1024 * 1024),
        _ => None,
    }
}

/// Adaptive target chunk size based on file size.
#[must_use]
pub fn adaptive_target(file_size: u64) -> u64 {
    if file_size <= 16 * 1024 * 1024 {
        16 * 1024 // 16 KiB
    } else if file_size <= 1024 * 1024 * 1024 {
        64 * 1024 // 64 KiB
    } else if file_size <= 16 * 1024 * 1024 * 1024 {
        256 * 1024 // 256 KiB
    } else {
        1024 * 1024 // 1 MiB
    }
}

/// Check if a path string looks like a remote path (`[user@]host:path`).
///
/// A path is considered remote if it contains a colon before any `/`
/// and the part before the colon looks like a hostname (no path separators).
#[must_use]
pub fn is_remote_path(s: &str) -> bool {
    parse_remote_path(s).is_some()
}

/// Parse a remote path string into `(host, path)`.
///
/// Supports formats:
/// - `host:path`
/// - `user@host:path`
/// - `host:/absolute/path`
/// - `host:relative/path`
///
/// Returns `None` if the string doesn't match the remote pattern.
/// A colon in the first path component (before any `/`) triggers
/// remote detection.
#[must_use]
pub fn parse_remote_path(s: &str) -> Option<(&str, &str)> {
    // Trim whitespace
    let s = s.trim();

    // Must contain a colon
    let colon_pos = s.find(':')?;

    // Colon must be before any `/` or `\` (otherwise it's a Windows path or similar)
    let first_slash = s.find(|c: char| c == '/' || c == '\\');
    if let Some(slash_pos) = first_slash {
        if colon_pos > slash_pos {
            return None; // colon after first path separator — not remote
        }
    }

    // Colon at start? Not remote.
    if colon_pos == 0 {
        return None;
    }

    let host = &s[..colon_pos];
    let path = &s[colon_pos + 1..];

    // Host part must not be empty
    if host.is_empty() {
        return None;
    }

    // Host part must not contain path separators
    if host.contains('/') || host.contains('\\') {
        return None;
    }

    // Single letter + colon is a Windows drive letter, not a remote path
    if host.len() == 1 && host.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }

    Some((host, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_size_bytes() {
        assert_eq!(parse_size("1024"), Some(1024));
        assert_eq!(parse_size("1024b"), Some(1024));
    }

    #[test]
    fn test_parse_size_kib() {
        assert_eq!(parse_size("64k"), Some(65536));
        assert_eq!(parse_size("1K"), Some(1024));
    }

    #[test]
    fn test_parse_size_mib() {
        assert_eq!(parse_size("1m"), Some(1_048_576));
        assert_eq!(parse_size("16MB"), Some(16_777_216));
    }

    #[test]
    fn test_parse_size_gib() {
        assert_eq!(parse_size("1g"), Some(1_073_741_824));
    }

    #[test]
    fn test_parse_size_invalid() {
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("xyz"), None);
    }

    #[test]
    fn test_remote_path_parsing() {
        // Remote paths
        assert_eq!(parse_remote_path("host:/path/to/file"), Some(("host", "/path/to/file")));
        assert_eq!(parse_remote_path("server:relative/path"), Some(("server", "relative/path")));
        assert_eq!(parse_remote_path("user@host:path"), Some(("user@host", "path")));
        assert_eq!(parse_remote_path("192.168.1.1:/data"), Some(("192.168.1.1", "/data")));

        // Local paths (not remote)
        assert!(parse_remote_path("/local/path").is_none());
        assert!(parse_remote_path("relative/path").is_none());
        assert!(parse_remote_path("C:\\windows\\path").is_none());
        assert!(parse_remote_path("").is_none());
        assert!(parse_remote_path(":path").is_none());
    }

    #[test]
    fn test_remote_path_isolation() {
        // A file named "host:path" in current dir is NOT detected as remote
        // if the file actually exists (we can't check that here, but the
        // parser should correctly identify the remote pattern.)
        let cases: &[(&str, bool)] = &[
            ("/absolute/path", false),
            ("./relative/path", false),
            ("host:/absolute", true),
            ("host:relative", true),
            ("host:", true), // edge case — remote path with empty path part
            (":notremote", false),
            ("host", false), // no colon at all
        ];
        for (input, expected) in cases {
            assert_eq!(is_remote_path(input), *expected, "is_remote_path({input:?})");
        }
    }
}
