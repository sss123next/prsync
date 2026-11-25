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

    /// Source path (file or directory)
    #[arg(value_name = "SOURCE")]
    pub source: PathBuf,

    /// Destination path (file or directory)
    #[arg(value_name = "DEST")]
    pub dest: PathBuf,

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

    // ── Advanced options ────────────────────────────────────────────

    /// Enable rsync-compatible mode
    #[arg(long)]
    pub rsync_compat: bool,

    /// Hash algorithm: xxh128, blake3 (default: xxh128)
    #[arg(long, default_value = "xxh128")]
    pub checksum: String,

    /// Compression level (1-19 for zstd, 1-12 for lz4)
    #[arg(long, default_value = "1")]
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
fn adaptive_target(file_size: u64) -> u64 {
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
}
