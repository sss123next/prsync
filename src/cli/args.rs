//! Native CLI argument parsing using clap.
//!
//! Phase 0 provides a minimal set of options mirroring rsync's core
//! flags. Extended options (network, compat, fine-grained filtering)
//! will be added in later phases.

// `clippy::large_unopt_stack_frames` fires on the `Parser` derive below: the
// generated `from_arg_matches` builds the whole `Args` on the stack before
// handing it back, which is inherent to a derived clap parser and has no
// in-source fix.  The lint's span is the derive token itself, so only a
// module-level level-down reaches it.
#![allow(clippy::large_unopt_stack_frames)]

use std::path::PathBuf;

use crate::net;
use clap::Parser;

/// High-performance rsync-compatible file synchroniser — 10G+ LAN & local.
#[derive(Parser, Debug, Clone)]
#[command(name = "prsync", version, about, long_about = None, disable_help_flag = true)]
pub struct Args {
    // ── Positional arguments ────────────────────────────────────────
    /// Source path (file or directory); use `host:path` for remote source
    #[arg(value_name = "SOURCE", required_unless_present_any = &["daemon", "server", "bench_server", "bench_client", "bench_suite", "bench_profile", "bench_validate"])]
    pub source: Option<String>,

    /// Destination path (file or directory); use `host:path` for remote dest.
    /// In daemon/server mode, defaults to current directory if omitted.
    #[arg(value_name = "DEST", required_unless_present_any = &["daemon", "server", "bench_server", "bench_client", "bench_suite", "bench_profile", "bench_validate"])]
    pub dest: Option<String>,

    /// Explicit destination path (hidden). Used by SSH orchestration/server
    /// mode to pass the dest path as a named argument instead of positional.
    #[arg(long = "dest", hide = true)]
    pub dest_explicit: Option<String>,

    // ── Help (manual, since we use -h for --human-readable) ──────────
    /// Print help
    #[arg(long = "help")]
    pub help: bool,

    // ── Behaviour flags ─────────────────────────────────────────────
    /// Archive mode: -rlptgoD (recursive, links, perms, times, group,
    /// owner, devices). Equivalent to -rlptgoD.
    #[arg(short = 'a', long, overrides_with = "no_archive")]
    pub archive: bool,
    #[arg(long = "no-archive", hide = true, overrides_with = "archive")]
    pub no_archive: bool,

    /// Recurse into directories
    #[arg(short = 'r', long, overrides_with = "no_recursive")]
    pub recursive: bool,
    #[arg(long = "no-recursive", hide = true, overrides_with = "recursive")]
    pub no_recursive: bool,

    /// Verbose output
    #[arg(short = 'v', long, overrides_with = "no_verbose")]
    pub verbose: bool,
    #[arg(long = "no-verbose", hide = true, overrides_with = "verbose")]
    pub no_verbose: bool,

    /// Compress data during transfer
    #[arg(short = 'z', long, overrides_with = "no_compress")]
    pub compress: bool,
    #[arg(long = "no-compress", hide = true, overrides_with = "compress")]
    pub no_compress: bool,

    /// Preserve modification times
    #[arg(short = 't', long, overrides_with = "no_times")]
    pub times: bool,
    #[arg(long = "no-times", hide = true, overrides_with = "times")]
    pub no_times: bool,

    /// Delete extraneous files from destination directories
    #[arg(long, overrides_with = "no_delete")]
    pub delete: bool,
    #[arg(long = "no-delete", hide = true, overrides_with = "delete")]
    pub no_delete: bool,

    /// Show progress during transfer
    #[arg(short = 'P', long, overrides_with = "no_progress")]
    pub progress: bool,
    #[arg(long = "no-progress", hide = true, overrides_with = "progress")]
    pub no_progress: bool,

    /// Perform a trial run with no changes made
    #[arg(short = 'n', long, overrides_with = "no_dry_run")]
    pub dry_run: bool,
    #[arg(long = "no-dry-run", hide = true, overrides_with = "dry_run")]
    pub no_dry_run: bool,

    /// Output numbers in human-readable format
    #[arg(
        short = 'h',
        long = "human-readable",
        overrides_with = "no_human_readable"
    )]
    pub human_readable: bool,
    #[arg(
        long = "no-human-readable",
        hide = true,
        overrides_with = "human_readable"
    )]
    pub no_human_readable: bool,

    /// Print file-change summary
    #[arg(
        short = 'i',
        long = "itemize-changes",
        overrides_with = "no_itemize_changes"
    )]
    pub itemize_changes: bool,
    #[arg(
        long = "no-itemize-changes",
        hide = true,
        overrides_with = "itemize_changes"
    )]
    pub no_itemize_changes: bool,

    /// Output statistics at the end
    #[arg(long, overrides_with = "no_stats")]
    pub stats: bool,
    #[arg(long = "no-stats", hide = true, overrides_with = "stats")]
    pub no_stats: bool,

    /// Handle sparse files efficiently (mapped from rsync -S)
    #[arg(long, hide = true, overrides_with = "no_sparse")]
    pub sparse: bool,
    #[arg(long = "no-sparse", hide = true, overrides_with = "sparse")]
    pub no_sparse: bool,

    /// Suppress non-error messages (mapped from rsync -q)
    #[arg(long, hide = true, overrides_with = "no_quiet")]
    pub quiet: bool,
    #[arg(long = "no-quiet", hide = true, overrides_with = "quiet")]
    pub no_quiet: bool,

    /// Skip based on checksum, not mod-time & size (mapped from rsync -c)
    #[arg(
        long = "checksum-skip",
        hide = true,
        overrides_with = "no_checksum_skip"
    )]
    pub checksum_skip: bool,
    #[arg(
        long = "no-checksum-skip",
        hide = true,
        overrides_with = "checksum_skip"
    )]
    pub no_checksum_skip: bool,

    /// One file system: don't cross filesystem boundaries (-x)
    #[arg(
        short = 'x',
        long = "one-file-system",
        overrides_with = "no_one_file_system"
    )]
    pub one_file_system: bool,
    #[arg(
        long = "no-one-file-system",
        hide = true,
        overrides_with = "one_file_system"
    )]
    pub no_one_file_system: bool,

    /// Preserve hard links (-H)
    #[arg(short = 'H', overrides_with = "no_hard_links")]
    pub hard_links: bool,
    #[arg(long = "no-hard-links", hide = true, overrides_with = "hard_links")]
    pub no_hard_links: bool,

    /// Preserve extended attributes (-X)
    #[arg(short = 'X', long, overrides_with = "no_xattrs")]
    pub xattrs: bool,
    #[arg(long = "no-xattrs", hide = true, overrides_with = "xattrs")]
    pub no_xattrs: bool,

    /// Copy symlinks as symlinks (-l)
    #[arg(short = 'l', long, overrides_with = "no_links")]
    pub links: bool,
    #[arg(long = "no-links", hide = true, overrides_with = "links")]
    pub no_links: bool,

    /// Preserve ACLs (-A, implies --xattrs for POSIX ACL xattrs)
    #[arg(short = 'A', long, overrides_with = "no_acls")]
    pub acls: bool,
    #[arg(long = "no-acls", hide = true, overrides_with = "acls")]
    pub no_acls: bool,

    /// Preserve owner (super-user only, -o)
    #[arg(short = 'o', long, overrides_with = "no_owner")]
    pub owner: bool,
    #[arg(long = "no-owner", hide = true, overrides_with = "owner")]
    pub no_owner: bool,

    /// Preserve group (-g)
    #[arg(short = 'g', long, overrides_with = "no_group")]
    pub group: bool,
    #[arg(long = "no-group", hide = true, overrides_with = "group")]
    pub no_group: bool,

    /// Preserve device files (character and block specials, -D)
    #[arg(short = 'D', long, overrides_with = "no_devices")]
    pub devices: bool,
    #[arg(long = "no-devices", hide = true, overrides_with = "devices")]
    pub no_devices: bool,
    /// Preserve special files (FIFOs; sockets are never transferred)
    #[arg(long, overrides_with = "no_specials")]
    pub specials: bool,
    #[arg(long = "no-specials", hide = true, overrides_with = "specials")]
    pub no_specials: bool,

    // ── Filter rules ───────────────────────────────────────────────
    /// Exclude files matching PATTERN
    #[arg(long, conflicts_with = "rsync_compat")]
    pub exclude: Vec<String>,

    /// Don't exclude files matching PATTERN
    #[arg(long)]
    pub include: Vec<String>,

    // ── Network profile ────────────────────────────────────────────
    /// Network performance profile: lan, internet, lossy.
    ///
    /// Each profile sets sensible defaults for transport, compression,
    /// socket buffers, parallel streams, chunk sizes and timeouts.
    /// Individual flags (--quic, --compress, --block-size, etc.)
    /// override the profile.
    ///
    ///   lan      — max throughput (TCP, no compression, 4 MiB buffers,
    ///               4 parallel streams, 256 KiB+ chunks)
    ///   internet — balanced (TCP, lz4 l1, 1 MiB buffers, 2 streams,
    ///               64 KiB chunks)
    ///   lossy    — loss-tolerant (QUIC, lz4 l1, 512 KiB buffers,
    ///               1 stream, 16 KiB chunks, long timeouts)
    #[arg(long, default_value = "lan")]
    pub profile: NetworkProfile,

    /// Socket send/receive buffer size (e.g. "4m", "1m", "512k").
    /// Overrides profile default when set.
    #[arg(long = "socket-buf")]
    pub socket_buf: Option<String>,

    /// Number of parallel transport streams (default: profile-dependent).
    /// More streams can improve throughput on high-latency links.
    #[arg(long = "par-streams")]
    pub par_streams: Option<usize>,

    /// Batch buffer size in bytes for frame encoding (default: profile-dependent).
    /// Larger batches reduce syscall overhead at the cost of latency.
    #[arg(long = "batch-buf")]
    pub batch_buf: Option<usize>,

    /// Max files per BatchFileList batch (default: 1000).
    /// Controls how many file manifests are sent together; higher
    /// values reduce per-batch overhead but increase memory for
    /// in-flight manifests.
    #[arg(long = "batch-files", default_value = "1000")]
    pub batch_files: usize,

    /// Max estimated manifest memory per batch in MiB (default: 256).
    /// Batch is cut when accumulated manifest memory exceeds this
    /// value (estimated from file size / chunk size × 28 bytes per
    /// chunk).  Prevents OOM when transferring repos with huge files.
    #[arg(long = "batch-memory", default_value = "256")]
    pub batch_memory_mb: usize,

    // ── Advanced options ────────────────────────────────────────────
    /// Enable rsync-compatible mode
    #[arg(long, overrides_with = "no_rsync_compat")]
    pub rsync_compat: bool,
    #[arg(long = "no-rsync-compat", hide = true, overrides_with = "rsync_compat")]
    pub no_rsync_compat: bool,

    /// Run in daemon mode (listen for incoming connections)
    #[arg(long)]
    pub daemon: bool,

    /// Run in server mode (read/write prsync protocol via stdin/stdout).
    /// Used internally over SSH tunnels; not intended for direct use.
    #[arg(long, hide = true)]
    pub server: bool,

    /// Listen address for daemon mode (default: 0.0.0.0:8731)
    #[arg(long, default_value = "0.0.0.0:8731")]
    pub listen: String,

    /// Exit after handling one connection (daemon mode).
    ///
    /// Used implicitly by SSH orchestration so the daemon doesn't
    /// outlive the SSH control connection.  A dangling daemon holds
    /// the listen port and causes "port busy" on subsequent runs.
    #[arg(long, overrides_with = "no_oneshot")]
    pub oneshot: bool,
    #[arg(long = "no-oneshot", hide = true, overrides_with = "oneshot")]
    pub no_oneshot: bool,

    /// Enable TLS for native protocol (default: plain TCP for max speed)
    #[arg(long, overrides_with = "no_tls")]
    pub tls: bool,
    #[arg(long = "no-tls", hide = true, overrides_with = "tls")]
    pub no_tls: bool,

    /// Use QUIC transport (UDP, always encrypted, multiplexed streams)
    #[arg(long, overrides_with = "no_quic")]
    pub quic: bool,
    #[arg(long = "no-quic", hide = true, overrides_with = "quic")]
    pub no_quic: bool,

    /// QUIC performance preset: fast, gigabit, internet.
    ///
    /// Each preset tunes MTU, flow-control windows, and idle timeout
    /// for the expected link speed. Individual `--quic-*` flags override.
    ///
    ///   fast     — lossless / loopback / 10GbE+ (MTU 9000, 8 MiB windows)
    ///   gigabit  — 1 GbE LAN (MTU 9000, 2 MiB windows)
    ///   internet — general WAN / lossy (MTU 1200, 512 KiB windows, long timeout)
    #[arg(long = "quic-preset", default_value = "fast")]
    pub quic_preset: QuicPreset,

    /// QUIC initial MTU (bytes). Larger values reduce per-packet overhead.
    /// Default depends on --quic-preset: 65535 (fast), 9000 (gigabit), 1200 (internet).
    #[arg(long = "quic-mtu")]
    pub quic_mtu: Option<u16>,

    /// QUIC per-stream receive window (bytes). Larger = more data in-flight.
    /// Default depends on --quic-preset.
    #[arg(long = "quic-stream-window")]
    pub quic_stream_window: Option<String>,

    /// QUIC connection-level receive window (bytes). Larger = more data in-flight.
    /// Default depends on --quic-preset.
    #[arg(long = "quic-conn-window")]
    pub quic_conn_window: Option<String>,

    /// QUIC connection idle timeout (seconds). 0 = no timeout.
    /// Default depends on --quic-preset.
    #[arg(long = "quic-idle-timeout")]
    pub quic_idle_timeout: Option<u64>,

    /// Peer fingerprint for TOFU verification (hex string)
    #[arg(long)]
    pub fingerprint: Option<String>,

    /// Hash algorithm: xxh128, blake3 (default: xxh128 — fastest)
    #[arg(long, default_value = "xxh128")]
    pub checksum: String,

    /// Compression algorithm: zstd, lz4 (default: lz4 — fastest)
    #[arg(long = "compress-choice", default_value = "lz4")]
    pub compress_choice: String,

    /// Compression level (1-19 for zstd, 1-12 for lz4)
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
    #[arg(long, overrides_with = "no_bench_compress")]
    pub bench_compress: bool,
    #[arg(
        long = "no-bench-compress",
        hide = true,
        overrides_with = "bench_compress"
    )]
    pub no_bench_compress: bool,

    /// Hash algorithm for benchmark: xxh128, blake3 (default: xxh128)
    #[arg(long, default_value = "xxh128")]
    pub bench_hash: String,

    // ── Parallelism ────────────────────────────────────────────────
    /// Number of parallel connections (1 = single, 4 = quad, etc.)
    /// For QUIC each connection gets its own crypto context — useful for
    /// multi-core throughput scaling.
    /// Set to 0 to auto-tune based on link speed and CPU cores.
    #[arg(long, default_value_t = 0)]
    pub parallel: usize,

    // ── Transport selection ────────────────────────────────────────
    /// Use SSH as the data transport tunnel (default: SSH only starts a
    /// remote daemon, then native TCP/TLS is used for data).
    ///
    /// When set, `[user@]host:path` targets use `ssh` as a pipe for the
    /// entire protocol stream — like traditional rsync over SSH.
    /// Without this flag, SSH is used only to orchestrate: it starts a
    /// prsync daemon on the remote side, then the client connects
    /// directly via native TCP (LAN) or TLS (WAN).
    #[arg(long, overrides_with = "no_ssh")]
    pub ssh: bool,
    #[arg(long = "no-ssh", hide = true, overrides_with = "ssh")]
    pub no_ssh: bool,

    /// Target link speed in Mbps for auto-tuning (e.g. "10000" for 10GbE).
    /// Only used when --parallel=0.  Default: detected from ethtool/sysfs.
    #[arg(long)]
    pub target_speed: Option<f64>,

    // ── Benchmark suite ────────────────────────────────────────────
    /// Run the full benchmark suite (all combinations of transport,
    /// compression, hash, and parallelism).  Appends results to
    /// `bench_report.md`.
    #[arg(long)]
    pub bench_suite: bool,

    /// Run a specific benchmark profile: fast-lan, balanced, secure,
    /// lossy, max-compress, local-nvme.  Implies --bench-suite.
    #[arg(long)]
    pub bench_profile: Option<String>,

    /// Run roundtrip validation for all transport/compression/hash
    /// combinations.  Verifies file integrity after each transfer.
    #[arg(long)]
    pub bench_validate: bool,

    /// Number of times to run each benchmark configuration.
    /// Higher values improve statistical accuracy.  Default: 1.
    #[arg(long, default_value_t = 1)]
    pub bench_runs: usize,
}

/// Network performance profile — presets for LAN / Internet / Lossy links.
///
/// Each profile sets sensible defaults for transport, compression,
/// socket buffers, parallel streams, chunk sizes, and timeouts.
/// Individual flags (`--quic`, `--compress`, `--block-size`, etc.)
/// override the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum NetworkProfile {
    /// Max throughput on low-latency high-bandwidth links (LAN, 10GbE).
    ///
    /// - Transport: TCP (no encryption overhead)
    /// - Compression: none (CPU → bandwidth trade-off on fast links)
    /// - Socket buffers: 4 MiB
    /// - Parallel streams: 4
    /// - Chunk target: 256 KiB+
    /// - Batch buffer: 4 MiB
    /// - Timeout: 30 s
    Lan,
    /// Balanced for moderate-bandwidth links (cable, fibre, office WAN).
    ///
    /// - Transport: TCP
    /// - Compression: lz4 level 1
    /// - Socket buffers: 1 MiB
    /// - Parallel streams: 2
    /// - Chunk target: 64 KiB
    /// - Batch buffer: 1 MiB
    /// - Timeout: 60 s
    Internet,
    /// Lossy / high-latency links (mobile, satellite, congested WiFi).
    ///
    /// - Transport: QUIC (UDP, per-packet encryption, no HOL blocking)
    /// - Compression: lz4 level 1
    /// - Socket buffers: 512 KiB
    /// - Parallel streams: 1 (QUIC is multiplexed natively)
    /// - Chunk target: 16–64 KiB
    /// - Batch buffer: 256 KiB
    /// - Timeout: 120 s
    Lossy,
}

/// QUIC performance preset — tunes MTU, flow-control windows, and idle
/// timeout for the expected link speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum QuicPreset {
    /// Lossless / loopback / 10GbE+ (MTU 9000, 8 MiB windows, short timeout).
    Fast,
    /// 1 GbE LAN (MTU 9000, 2 MiB windows).
    Gigabit,
    /// General WAN / lossy links (MTU 1200, 512 KiB windows, long timeout).
    Internet,
}

impl Args {
    // ── Negation-aware flag helpers ─────────────────────────────

    /// Evaluate a flag that can be negated via `--no-*`.
    ///
    /// Returns `false` when the negation flag is set, otherwise
    /// returns `value`.  Use this for stand-alone boolean flags.
    #[inline]
    fn flag(&self, value: bool, negated: bool) -> bool {
        !negated && value
    }

    /// Evaluate a flag that is also implied by another flag (e.g.
    /// archive) and can be negated via `--no-*`.
    ///
    /// Returns `false` when the negation flag is set, otherwise
    /// returns `value || implied`.  This lets `--no-times` override
    /// `--archive`'s implication.
    #[inline]
    fn flag_or(&self, value: bool, implied: bool, negated: bool) -> bool {
        if negated {
            false
        } else {
            value || implied
        }
    }

    // ── Flag helpers ────────────────────────────────────────────

    /// Whether archive mode is active (sets -rlptgoD).
    #[inline]
    pub fn is_archive(&self) -> bool {
        self.flag(self.archive, self.no_archive)
    }

    /// Whether to preserve owner (-o or -a).
    #[inline]
    pub fn should_preserve_owner(&self) -> bool {
        self.flag_or(self.owner, self.archive, self.no_owner)
    }

    /// Whether to preserve group (-g or -a).
    #[inline]
    pub fn should_preserve_group(&self) -> bool {
        self.flag_or(self.group, self.archive, self.no_group)
    }

    /// Whether to preserve device files (-D or -a).
    #[inline]
    pub fn should_preserve_devices(&self) -> bool {
        self.flag_or(self.devices, self.archive, self.no_devices)
    }

    /// Whether to preserve FIFOs (`--specials`).  In rsync `-D` is
    /// `--devices --specials` and `-a` implies `-D`, so either one
    /// implies this too.
    #[inline]
    pub fn should_preserve_specials(&self) -> bool {
        self.flag_or(
            self.specials,
            self.archive || self.devices,
            self.no_specials,
        )
    }

    /// Whether to preserve modification times (-t or -a).
    #[inline]
    pub fn should_preserve_times(&self) -> bool {
        self.flag_or(self.times, self.archive, self.no_times)
    }

    /// Whether to preserve symlinks as symlinks (-l or -a).
    #[inline]
    pub fn should_preserve_links(&self) -> bool {
        self.flag_or(self.links, self.archive, self.no_links)
    }

    /// Resolve effective chunk size based on profile, args, and file size.
    ///
    /// For LAN profiles with large MTU (≥9000), chunk size is scaled up
    /// to reduce per-chunk overhead.  Simple heuristic: MTU-aware
    /// adaptive sizing relative to the base target.
    pub fn effective_chunk_size(&self, file_size: u64) -> u64 {
        if let Some(ref bs) = self.block_size {
            return parse_size(bs).unwrap_or_else(|| self.profile_chunk_target());
        }

        let base = self.profile_chunk_target();

        // MTU-aware upscaling: if interface supports jumbo frames,
        // bump chunk size to reduce protocol overhead.
        let mtu_boost = if self.profile == NetworkProfile::Lan {
            let mtu = net::detect_interface_mtu("127.0.0.1:1", 1500);
            if mtu >= 9000 {
                4
            } else if mtu >= 4000 {
                2
            } else {
                1
            }
        } else {
            1
        };

        let base = base * mtu_boost;

        // File-size adaptive scaling
        if file_size <= base * 4 {
            base / 2 // small files: finer granularity
        } else if file_size >= 16 * 1024 * 1024 * 1024 {
            base * 4 // huge files: coarser chunks
        } else {
            base
        }
    }

    /// Default chunk target for the active profile.
    fn profile_chunk_target(&self) -> u64 {
        match self.profile {
            NetworkProfile::Lan => 1024 * 1024, // 1 MiB — fewer chunks, higher throughput
            NetworkProfile::Internet => 64 * 1024, // 64 KiB
            NetworkProfile::Lossy => 32 * 1024, // 32 KiB (finer granularity for loss recovery)
        }
    }

    /// Socket send/receive buffer size in bytes.
    pub fn socket_buffer_size(&self) -> usize {
        if let Some(ref s) = self.socket_buf {
            parse_size(s).unwrap_or(self.profile_socket_buf()) as usize
        } else {
            self.profile_socket_buf() as usize
        }
    }

    fn profile_socket_buf(&self) -> u64 {
        match self.profile {
            NetworkProfile::Lan => 4 * 1024 * 1024,  // 4 MiB
            NetworkProfile::Internet => 1024 * 1024, // 1 MiB
            NetworkProfile::Lossy => 512 * 1024,     // 512 KiB
        }
    }

    /// Number of parallel transport streams.
    pub fn parallel_streams(&self) -> usize {
        if let Some(n) = self.par_streams {
            n.max(1)
        } else {
            self.profile_parallel_streams()
        }
    }

    fn profile_parallel_streams(&self) -> usize {
        match self.profile {
            NetworkProfile::Lan => 4,
            NetworkProfile::Internet => 2,
            NetworkProfile::Lossy => 1, // QUIC has built-in multiplexing
        }
    }

    /// Frame-encoding batch buffer size in bytes.
    pub fn batch_buffer_size(&self) -> usize {
        if let Some(n) = self.batch_buf {
            n.max(4096)
        } else {
            self.profile_batch_buf()
        }
    }

    fn profile_batch_buf(&self) -> usize {
        match self.profile {
            NetworkProfile::Lan => 4 * 1024 * 1024,  // 4 MiB
            NetworkProfile::Internet => 1024 * 1024, // 1 MiB
            NetworkProfile::Lossy => 256 * 1024,     // 256 KiB
        }
    }

    /// Connection / I/O timeout.
    pub fn timeout(&self) -> std::time::Duration {
        match self.profile {
            NetworkProfile::Lan => std::time::Duration::from_secs(30),
            NetworkProfile::Internet => std::time::Duration::from_secs(60),
            NetworkProfile::Lossy => std::time::Duration::from_secs(120),
        }
    }

    /// Whether the profile implies QUIC (lossy) or TCP/TLS.
    pub fn profile_uses_quic(&self) -> bool {
        self.profile == NetworkProfile::Lossy
    }

    /// Whether the profile implies compression should be on by default.
    pub fn profile_compression(&self) -> bool {
        match self.profile {
            NetworkProfile::Lan => false,     // CPU better spent elsewhere
            NetworkProfile::Internet => true, // save bandwidth
            NetworkProfile::Lossy => true,    // save bandwidth
        }
    }

    /// Effective compression: explicit `-z` or profile default.
    /// `--no-compress` explicitly disables compression.
    pub fn effective_compress(&self) -> bool {
        self.flag_or(self.compress, self.profile_compression(), self.no_compress)
    }

    /// Effective transport: explicit `--quic` / `--tls` or profile default.
    /// `--no-quic` and `--no-tls` explicitly negate their respective transports.
    /// Returns `Some(true)` for QUIC, `Some(false)` for TLS, `None` for TCP.
    pub fn effective_transport(&self) -> Option<bool> {
        // --no-quic overrides both explicit --quic and profile default
        let want_quic = self.quic || self.profile_uses_quic();
        let want_quic = if self.no_quic { false } else { want_quic };

        if want_quic {
            return Some(true);
        }

        // --no-tls overrides explicit --tls
        let want_tls = if self.no_tls { false } else { self.tls };

        if want_tls {
            return Some(false);
        }

        None // plain TCP
    }

    // ── QUIC tuning helpers ─────────────────────────────────────

    /// Resolved QUIC initial MTU.
    pub fn quic_mtu(&self) -> u16 {
        if let Some(mtu) = self.quic_mtu {
            return mtu;
        }
        match self.quic_preset {
            QuicPreset::Fast => 9000,
            QuicPreset::Gigabit => 9000,
            QuicPreset::Internet => 1200,
        }
    }

    /// Resolved QUIC per-stream receive window (bytes).
    pub fn quic_stream_window(&self) -> u64 {
        if let Some(ref s) = self.quic_stream_window {
            if let Some(v) = parse_size(s) {
                return v;
            }
        }
        match self.quic_preset {
            QuicPreset::Fast => 8 * 1024 * 1024,    // 8 MiB
            QuicPreset::Gigabit => 2 * 1024 * 1024, // 2 MiB
            QuicPreset::Internet => 512 * 1024,     // 512 KiB
        }
    }

    /// Resolved QUIC connection-level receive window (bytes).
    pub fn quic_conn_window(&self) -> u64 {
        if let Some(ref s) = self.quic_conn_window {
            if let Some(v) = parse_size(s) {
                return v;
            }
        }
        match self.quic_preset {
            QuicPreset::Fast => 32 * 1024 * 1024,    // 32 MiB
            QuicPreset::Gigabit => 8 * 1024 * 1024,  // 8 MiB
            QuicPreset::Internet => 2 * 1024 * 1024, // 2 MiB
        }
    }

    /// Resolved QUIC idle timeout.
    pub fn quic_idle_timeout(&self) -> std::time::Duration {
        if let Some(secs) = self.quic_idle_timeout {
            return std::time::Duration::from_secs(secs);
        }
        match self.quic_preset {
            QuicPreset::Fast => std::time::Duration::from_secs(15),
            QuicPreset::Gigabit => std::time::Duration::from_secs(30),
            QuicPreset::Internet => std::time::Duration::from_secs(120),
        }
    }

    /// Get source path string (may be empty for bench modes).
    pub fn source(&self) -> &str {
        self.source.as_deref().unwrap_or("")
    }

    /// Get dest path string (may be empty for bench modes).
    pub fn dest(&self) -> &str {
        self.dest.as_deref().unwrap_or("")
    }

    /// Check if the source string looks like a remote path (`host:path`).
    pub fn is_remote_source(&self) -> bool {
        self.source.as_ref().is_some_and(|s| is_remote_path(s))
    }

    /// Check if the dest string looks like a remote path (`host:path`).
    pub fn is_remote_dest(&self) -> bool {
        self.dest.as_ref().is_some_and(|s| is_remote_path(s))
    }

    /// Parse remote source into `(host, path)`.
    pub fn remote_source(&self) -> Option<(&str, &str)> {
        self.source.as_deref().and_then(|s| parse_remote_path(s))
    }

    /// Parse remote dest into `(host, path)`.
    pub fn remote_dest(&self) -> Option<(&str, &str)> {
        self.dest.as_deref().and_then(|s| parse_remote_path(s))
    }

    /// Get source as `PathBuf` (for local paths only).
    pub fn source_path(&self) -> Option<PathBuf> {
        if self.is_remote_source() {
            None
        } else {
            self.source.as_ref().map(PathBuf::from)
        }
    }

    /// Get dest as `PathBuf` (for local paths only).
    pub fn dest_path(&self) -> Option<PathBuf> {
        if self.is_remote_dest() {
            None
        } else {
            self.dest.as_ref().map(PathBuf::from)
        }
    }

    /// Resolve effective destination path: checks `--dest` (explicit named),
    /// then positional DEST, then falls back to current directory.
    ///
    /// Used in daemon/server mode where the dest may come via `--dest` from
    /// SSH orchestration or SSH tunnel commands.
    pub fn effective_dest(&self) -> String {
        self.dest_explicit
            .as_deref()
            .or(self.dest.as_deref())
            .unwrap_or(".")
            .to_string()
    }

    /// Resolve effective destination as `PathBuf`.
    pub fn effective_dest_path(&self) -> PathBuf {
        PathBuf::from(self.effective_dest())
    }

    /// Resolve a remote path into a hostname and path.
    /// Returns `None` if path doesn't match `[user@]host:path` pattern.
    #[must_use]
    pub fn parse_remote_path(s: &str) -> Option<(&str, &str)> {
        parse_remote_path(s)
    }

    // ── URL / scheme parsing ──────────────────────────────────────

    /// Parse source as a structured URL target (supports `prsync://`,
    /// `rsync://`, `[user@]host:path`, and local paths).
    #[must_use]
    pub fn parsed_source(&self) -> Option<crate::cli::url::ParsedUrl> {
        self.source
            .as_deref()
            .and_then(|s| crate::cli::url::parse_target(s, self.port))
    }

    /// Parse dest as a structured URL target.
    #[must_use]
    pub fn parsed_dest(&self) -> Option<crate::cli::url::ParsedUrl> {
        self.dest
            .as_deref()
            .and_then(|s| crate::cli::url::parse_target(s, self.port))
    }

    /// Resolve what kind of transport to use for a remote target.
    ///
    /// Returns one of:
    /// - `"ssh-tunnel"` — use SSH as data transport (--ssh flag)
    /// - `"native"` — connect directly via TCP/TLS (prsync:// or default)
    /// - `"ssh-orch"` — SSH to start daemon, then native protocol (default for host:path)
    /// - `"rsync-compat"` — rsync compatibility mode (rsync://)
    #[must_use]
    pub fn transport_mode_for(&self, parsed: &crate::cli::url::ParsedUrl) -> &'static str {
        use crate::cli::url::RemoteScheme;
        match parsed.scheme {
            RemoteScheme::Prsync => "native",
            RemoteScheme::Rsync => "rsync-compat",
            RemoteScheme::SshOrchestrated => {
                if self.ssh {
                    "ssh-tunnel"
                } else {
                    "ssh-orch"
                }
            }
        }
    }

    /// True if the target scheme implies rsync compatibility mode.
    #[must_use]
    pub fn is_rsync_url(&self) -> bool {
        self.parsed_source()
            .as_ref()
            .map(|u| u.scheme == crate::cli::url::RemoteScheme::Rsync)
            .unwrap_or(false)
            || self
                .parsed_dest()
                .as_ref()
                .map(|u| u.scheme == crate::cli::url::RemoteScheme::Rsync)
                .unwrap_or(false)
    }

    /// Determine whether we should connect to this host with TLS (WAN)
    /// or TCP (LAN), given current settings.
    ///
    /// Returns `Some(true)` for QUIC, `Some(false)` for TLS, `None` for TCP.
    /// For remote hosts on private networks, `None` (TCP) is used unless
    /// `--tls` or `--quic` is explicitly set.
    pub fn transport_for_host(&self, host: &str) -> Option<bool> {
        // Explicit flags take precedence, respecting --no-* negation
        if self.quic && !self.no_quic {
            return Some(true);
        }
        if self.tls && !self.no_tls {
            return Some(false);
        }
        if !self.no_quic && self.profile_uses_quic() {
            return Some(true);
        }

        // Auto-detect: use TLS for WAN, TCP for LAN
        if crate::cli::url::is_local_network(host) {
            None // plain TCP
        } else {
            Some(false) // TLS for non-local
        }
    }
}

/// Parse a human-readable size string (e.g. "64k", "1m", "256K").
fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num_part, unit_part) =
        s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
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
    let first_slash = s.find(['/', '\\']);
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
        assert_eq!(
            parse_remote_path("host:/path/to/file"),
            Some(("host", "/path/to/file"))
        );
        assert_eq!(
            parse_remote_path("server:relative/path"),
            Some(("server", "relative/path"))
        );
        assert_eq!(
            parse_remote_path("user@host:path"),
            Some(("user@host", "path"))
        );
        assert_eq!(
            parse_remote_path("192.168.1.1:/data"),
            Some(("192.168.1.1", "/data"))
        );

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
            assert_eq!(
                is_remote_path(input),
                *expected,
                "is_remote_path({input:?})"
            );
        }
    }

    #[test]
    fn test_devices_and_specials_flag_semantics() {
        let parse = |flags: &[&str]| {
            let mut argv = vec!["prsync", "src", "dst"];
            argv.extend_from_slice(flags);
            Args::parse_from(argv)
        };

        // Off by default.
        let a = parse(&[]);
        assert!(!a.should_preserve_devices());
        assert!(!a.should_preserve_specials());

        // -D implies both devices and specials (rsync: -D == --devices --specials).
        let a = parse(&["-D"]);
        assert!(a.should_preserve_devices());
        assert!(a.should_preserve_specials());

        // -a implies -D, hence both.
        let a = parse(&["-a"]);
        assert!(a.should_preserve_devices());
        assert!(a.should_preserve_specials());

        // --specials on its own turns on FIFOs only.
        let a = parse(&["--specials"]);
        assert!(!a.should_preserve_devices());
        assert!(a.should_preserve_specials());

        // --no-specials cancels the -D implication for FIFOs only.
        let a = parse(&["-D", "--no-specials"]);
        assert!(a.should_preserve_devices());
        assert!(!a.should_preserve_specials());
    }
}
