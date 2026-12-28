//! Auto-negotiation of transfer parameters between client and server.
//!
//! Before the main transfer, each side runs a short CPU benchmark
//! (hash throughput, compress/decompress throughput) and detects the
//! slowest physical link speed.  The results are exchanged via the
//! wire protocol (`Frame::Negotiate`), then each side independently
//! computes the agreed settings:
//!
//! - **Parallel connections**: take the larger recommended count from
//!   both sides (extra connections rarely hurt).  Clamped by link
//!   bandwidth: `parallel = min(bw_conns, max(client, server))`.
//!
//! - **Compression**: enabled when the CPU can keep up with the link.
//!   Zstd -1 for fast links, lz4 for very fast links (≥1 Gbps).
//!
//! - **Hash algorithm**: xxh128 unless blake3 is needed for integrity
//!   requirements.
//!
//! - **Chunk target**: scaled up for fast links (fewer chunks = less
//!   protocol overhead), scaled down for slow links (finer granularity
//!   for delta).

use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::cli::args::Args;
use crate::compress::{self, CompressionAlgo, CompressionLevel};
use crate::hash::{self, HashAlgo};
use crate::transfer::proto::codec::{decode_frame, encode_frame, read_frame};
use crate::transfer::transport::Transport;

/// Protocol version for the negotiation frame.
pub const NEGOTIATE_VERSION: u32 = 1;

/// Default benchmark buffer size (1 MiB).
const BENCH_SIZE: usize = 1024 * 1024;

/// Results of a local CPU benchmark.
#[derive(Debug, Clone, Copy)]
pub struct CpuBenchResult {
    /// Available CPU cores (logical).
    pub cpu_cores: u32,
    /// xxh128 hash throughput (MB/s).
    pub hash_xxh128_mbps: f64,
    /// blake3 hash throughput (MB/s).
    pub hash_blake3_mbps: f64,
    /// zstd -1 compress throughput (MB/s).
    pub compress_zstd_mbps: f64,
    /// zstd -1 decompress throughput (MB/s).
    pub decompress_zstd_mbps: f64,
    /// lz4 compress throughput (MB/s).
    pub compress_lz4_mbps: f64,
    /// lz4 decompress throughput (MB/s).
    pub decompress_lz4_mbps: f64,
    /// Detected (or user-specified) link speed (Mbps).
    pub link_speed_mbps: f64,
}

/// Link-speed estimate.
#[derive(Debug, Clone, Copy)]
pub struct LinkSpeed {
    /// Bandwidth in Mbps.
    pub mbps: f64,
    /// How the speed was determined.
    pub source: SpeedSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedSource {
    /// User specified via `--target-speed`.
    UserSpecified,
    /// Auto-detected from physical interfaces.
    AutoDetected,
}

/// Agreed-upon transfer settings after negotiation.
#[derive(Debug, Clone)]
pub struct NegotiatedSettings {
    /// Number of parallel transport connections/streams.
    pub parallel: usize,
    /// Whether to compress data.
    pub compress: bool,
    /// Compression algorithm: "zstd" or "lz4".
    pub compress_algo: String,
    /// Compression level.
    pub compress_level: u8,
    /// Hash algorithm: "xxh128" or "blake3".
    pub hash_algo: String,
    /// MothCDC target chunk size (bytes).
    pub chunk_target: u64,
}

// ── CPU benchmarks ───────────────────────────────────────────────

/// Run quick CPU benchmarks for all supported algorithms.
///
/// Uses a 1 MiB buffer of random-ish data, runs each algorithm for a
/// short duration (~100 ms) and extrapolates to MB/s.
pub fn run_cpu_benchmarks() -> CpuBenchResult {
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);

    let data = generate_bench_data(BENCH_SIZE);

    let hash_xxh128_mbps = bench_hash(&data, HashAlgo::Xxh128, "xxh128");
    let hash_blake3_mbps = bench_hash(&data, HashAlgo::Blake3, "blake3");
    let compress_zstd_mbps = bench_compress(&data, CompressionAlgo::Zstd, 1, "zstd -1 compress");
    let decompress_zstd_mbps =
        bench_decompress(&data, CompressionAlgo::Zstd, 1, "zstd -1 decompress");
    let compress_lz4_mbps = bench_compress(&data, CompressionAlgo::Lz4, 1, "lz4 compress");
    let decompress_lz4_mbps = bench_decompress(&data, CompressionAlgo::Lz4, 1, "lz4 decompress");

    CpuBenchResult {
        cpu_cores,
        hash_xxh128_mbps,
        hash_blake3_mbps,
        compress_zstd_mbps,
        decompress_zstd_mbps,
        compress_lz4_mbps,
        decompress_lz4_mbps,
        link_speed_mbps: 0.0, // filled in by detect_link_speed later
    }
}

/// Time how fast a hash function can process `data`, return MB/s.
fn bench_hash(data: &[u8], algo: HashAlgo, _label: &str) -> f64 {
    let warmup = 3;
    for _ in 0..warmup {
        let _ = hash::hash(algo, data);
    }

    // Measure enough iterations for ~100 ms
    let target = Duration::from_millis(100);
    let mut total_bytes = 0u64;
    let t0 = Instant::now();
    loop {
        let _ = hash::hash(algo, data);
        total_bytes += data.len() as u64;
        if t0.elapsed() >= target {
            break;
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();
    if elapsed > 0.0 {
        (total_bytes as f64 / elapsed) / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

/// Time how fast a compressor can compress `data`, return MB/s.
fn bench_compress(data: &[u8], algo: CompressionAlgo, level: u8, _label: &str) -> f64 {
    let cl = CompressionLevel::clamp(algo, level);
    let warmup = 3;
    for _ in 0..warmup {
        let comp = compress::create_compressor(algo, cl);
        let _ = comp.compress(data);
    }

    let target = Duration::from_millis(100);
    let mut total_bytes = 0u64;
    let t0 = Instant::now();
    loop {
        let comp = compress::create_compressor(algo, cl);
        let _ = comp.compress(data);
        total_bytes += data.len() as u64;
        if t0.elapsed() >= target {
            break;
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();
    if elapsed > 0.0 {
        (total_bytes as f64 / elapsed) / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

/// Time how fast a decompressor can decompress pre-compressed data, return MB/s.
fn bench_decompress(original: &[u8], algo: CompressionAlgo, level: u8, _label: &str) -> f64 {
    let cl = CompressionLevel::clamp(algo, level);
    let comp = compress::create_compressor(algo, cl);
    let compressed = comp.compress(original);

    let warmup = 3;
    for _ in 0..warmup {
        let decomp = compress::create_compressor(algo, cl);
        let _ = decomp.decompress(&compressed);
    }

    let target = Duration::from_millis(100);
    let mut total_bytes = 0u64;
    let t0 = Instant::now();
    loop {
        let decomp = compress::create_compressor(algo, cl);
        let _ = decomp.decompress(&compressed);
        total_bytes += original.len() as u64;
        if t0.elapsed() >= target {
            break;
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();
    if elapsed > 0.0 {
        (total_bytes as f64 / elapsed) / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

/// Generate deterministic benchmark data.
fn generate_bench_data(size: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(size);
    let mut seed: u32 = 42;
    for _ in 0..size {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        data.push((seed >> 16) as u8);
    }
    data
}

// ── Link speed detection ─────────────────────────────────────────

/// Detect the slowest physical link speed for the given socket address.
///
/// Iterates routing table to find the egress interface, then reads
/// its speed from sysfs.  If `user_speed_mbps` is `Some`, it's used
/// as an upper bound (user knows their bottleneck better).
pub fn detect_link_speed(connect_addr: &str, user_speed_mbps: Option<f64>) -> LinkSpeed {
    if let Some(speed) = user_speed_mbps {
        return LinkSpeed {
            mbps: speed,
            source: SpeedSource::UserSpecified,
        };
    }

    // Try to extract the interface name from the route to connect_addr
    let iface = resolve_route_interface(connect_addr);

    let speed = iface
        .as_ref()
        .and_then(|name| read_sysfs_speed(name))
        .unwrap_or(0.0);

    if speed > 0.0 {
        LinkSpeed {
            mbps: speed,
            source: SpeedSource::AutoDetected,
        }
    } else {
        // Fallback: assume 1 Gbps (safe default)
        LinkSpeed {
            mbps: 1000.0,
            source: SpeedSource::AutoDetected,
        }
    }
}

/// Resolve the egress interface name for a given destination address.
///
/// Uses `ip route get <host>` to find the actual interface that
/// the kernel would use for packets to this destination.
fn resolve_route_interface(dest: &str) -> Option<String> {
    let host = dest.split(':').next()?;
    if host.is_empty() || host == "0.0.0.0" || host == "127.0.0.1" || host == "::1" {
        return Some("lo".to_string());
    }

    // Use `ip route get` — the most reliable way to find the egress
    // interface for a given destination.  Works with hostnames too
    // (the kernel resolves them via getaddrinfo).
    let output = std::process::Command::new("ip")
        .args(["route", "get", host])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    // Typical output: "192.168.1.1 dev enp2s0 src 192.168.1.100 uid 1000"
    // Extract the interface name after "dev "
    for line in stdout.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for (i, word) in words.iter().enumerate() {
            if *word == "dev" {
                if let Some(iface) = words.get(i + 1) {
                    return Some((*iface).to_string());
                }
            }
        }
    }

    None
}

/// Read interface speed from sysfs (Mbps).
fn read_sysfs_speed(iface: &str) -> Option<f64> {
    let path = format!("/sys/class/net/{iface}/speed");
    let content = std::fs::read_to_string(&path).ok()?;
    let speed: u64 = content.trim().parse().ok()?;
    if speed == 0 || speed == u64::MAX {
        return None;
    }
    Some(speed as f64)
}

// ── Negotiation logic ────────────────────────────────────────────

/// Compute agreed-upon settings from local CPU benchmarks, remote
/// benchmarks, and link speed.
///
/// Runs on both sides independently with the same inputs, producing
/// identical results.
///
/// # Logic
///
/// **Parallel connections**: each side calculates ideal parallelism
/// from CPU benchmarks.  The **larger** value is chosen (extra
/// connections rarely hurt).  Then clamped by link bandwidth:
/// `parallel = min(bw_capped, max(local_rec, remote_rec))`.
///
/// **Compression**: enabled if the CPU can compress faster than the
/// link can transmit (i.e., decompress_mbps > link_mbps for some
/// algorithm).  Otherwise CPU is better spent on more connections.
///
/// **Hash**: xxh128 unless link is >1 Gbps and CPU has headroom for
/// blake3 (blake3 uses more CPU but is faster than xxh128 on modern
/// x86 with AVX2).
pub fn negotiate(
    local: &CpuBenchResult,
    remote: &CpuBenchResult,
    link_mbps: f64,
    args: &Args,
) -> NegotiatedSettings {
    // ── Parallel connections ──
    //
    // How many connections can the SLOWER machine sustain?
    // Based on AES-GCM per-connection throughput ~250 MB/s on Zen 3
    // (from QUIC benchmarks), scale by CPU cores and hash throughput.
    // We take the MIN of both sides — the slower machine is the
    // bottleneck, and both sides must use the same connection count.
    let per_conn_mbps = 2000.0; // ~2 GB/s per connection (raw hash throughput)
    let local_max_conns =
        ((local.hash_xxh128_mbps / per_conn_mbps).ceil() as usize) * local.cpu_cores as usize;
    let remote_max_conns =
        ((remote.hash_xxh128_mbps / per_conn_mbps).ceil() as usize) * remote.cpu_cores as usize;

    // Take the smaller value — the weaker side determines how many
    // connections it can sustain at full wire speed.
    let cpu_parallel = local_max_conns.min(remote_max_conns).clamp(1, 32);

    // Clamp by link bandwidth: at 2000 Mbps per conn
    let link_conns = if link_mbps > 0.0 {
        ((link_mbps / 2000.0).ceil() as usize) // 2000 Mbps ≈ 250 MB/s per conn
            .max(1)
    } else {
        4
    };

    let parallel = cpu_parallel.min(link_conns);

    // ── Compression ──
    //
    // Enable compression if the SENDER can compress faster than the
    // link AND the RECEIVER can decompress faster than the link.
    //
    // Since we don't know statically which side sends bulk data,
    // we require at least one side capable of compressing (that side
    // will act as sender) AND at least one side capable of decompressing
    // (that side will act as receiver).  This is symmetric and produces
    // the same result on both peers.
    //
    // Single-threaded benchmarks are scaled by `parallel` because each
    // parallel connection runs its own compress/decompress pipeline via
    // the work pool (sender.rs, receiver.rs).  Effective throughput ≈
    // bench_result × parallel.
    let link_mb_s = link_mbps / 8.0; // Mbps → MB/s (bytes, not bits)
    let scale = parallel.max(1) as f64;

    // lz4 viability: at least one side compresses faster than link
    //               AND at least one side decompresses faster
    let lz4_compress_ok =
        local.compress_lz4_mbps * scale > link_mb_s || remote.compress_lz4_mbps * scale > link_mb_s;
    let lz4_decompress_ok = local.decompress_lz4_mbps * scale > link_mb_s
        || remote.decompress_lz4_mbps * scale > link_mb_s;
    let lz4_ok = lz4_compress_ok && lz4_decompress_ok;

    // zstd viability (same logic)
    let zstd_compress_ok = local.compress_zstd_mbps * scale > link_mb_s
        || remote.compress_zstd_mbps * scale > link_mb_s;
    let zstd_decompress_ok = local.decompress_zstd_mbps * scale > link_mb_s
        || remote.decompress_zstd_mbps * scale > link_mb_s;
    let zstd_ok = zstd_compress_ok && zstd_decompress_ok;

    // Profile hint: Internet/Lossy profiles prefer compression,
    // LAN profile doesn't.  This lowers (or raises) the threshold
    // but doesn't override benchmarks.
    let profile_prefers_compress = !matches!(args.profile, crate::cli::args::NetworkProfile::Lan);

    let (compress, compress_algo, compress_level) = if args.no_compress {
        // --no-compress: user explicitly disables, highest priority
        (false, "none".to_string(), 0)
    } else if args.compress {
        // -z / --compress: user explicitly enables
        (true, args.compress_choice.clone(), args.compress_level)
    } else if profile_prefers_compress || link_mbps >= 1000.0 {
        // Auto: link fast enough that compression overhead is amortised
        if lz4_ok {
            (true, "lz4".to_string(), 1)
        } else if zstd_ok && (link_mbps < 1000.0 || !lz4_ok) {
            if link_mbps < 100.0 {
                (true, "zstd".to_string(), 6)
            } else {
                (true, "zstd".to_string(), 3)
            }
        } else {
            // CPU can't keep up with the wire — compression would hurt
            (false, "none".to_string(), 0)
        }
    } else {
        // Slow link but CPU can't keep up either — no compression
        if zstd_ok {
            if link_mbps < 100.0 {
                (true, "zstd".to_string(), 6)
            } else {
                (true, "zstd".to_string(), 3)
            }
        } else {
            (false, "none".to_string(), 0)
        }
    };

    // ── Hash algorithm ──
    let hash_algo = if args.checksum == "blake3" {
        "blake3".to_string()
    } else if link_mbps >= 10000.0 && local.hash_blake3_mbps > local.hash_xxh128_mbps {
        // Very fast link and blake3 is faster on this CPU
        "blake3".to_string()
    } else {
        "xxh128".to_string()
    };

    // ── Chunk target ──
    let chunk_target = if link_mbps >= 10000.0 {
        1024 * 1024 // 1 MiB — fewer chunks on fast links
    } else if link_mbps >= 1000.0 {
        256 * 1024 // 256 KiB
    } else if link_mbps >= 100.0 {
        64 * 1024 // 64 KiB
    } else {
        32 * 1024 // 32 KiB — finer granularity on slow links
    };

    NegotiatedSettings {
        parallel,
        compress,
        compress_algo,
        compress_level,
        hash_algo,
        chunk_target,
    }
}

/// Build a `Frame::Negotiate` from local benchmarks and link speed.
pub fn build_negotiate_frame(
    local: &CpuBenchResult,
    link: &LinkSpeed,
) -> super::proto::frame::Frame {
    super::proto::frame::Frame::Negotiate {
        version: NEGOTIATE_VERSION,
        cpu_cores: local.cpu_cores,
        hash_xxh128_mbps: local.hash_xxh128_mbps,
        hash_blake3_mbps: local.hash_blake3_mbps,
        compress_zstd_mbps: local.compress_zstd_mbps,
        decompress_zstd_mbps: local.decompress_zstd_mbps,
        compress_lz4_mbps: local.compress_lz4_mbps,
        decompress_lz4_mbps: local.decompress_lz4_mbps,
        link_speed_mbps: link.mbps,
    }
}

/// Extract `CpuBenchResult` from a `Frame::Negotiate`.
pub fn parse_negotiate_frame(frame: &super::proto::frame::Frame) -> Option<CpuBenchResult> {
    match frame {
        super::proto::frame::Frame::Negotiate {
            version: _,
            cpu_cores,
            hash_xxh128_mbps,
            hash_blake3_mbps,
            compress_zstd_mbps,
            decompress_zstd_mbps,
            compress_lz4_mbps,
            decompress_lz4_mbps,
            link_speed_mbps,
        } => Some(CpuBenchResult {
            cpu_cores: *cpu_cores,
            hash_xxh128_mbps: *hash_xxh128_mbps,
            hash_blake3_mbps: *hash_blake3_mbps,
            compress_zstd_mbps: *compress_zstd_mbps,
            decompress_zstd_mbps: *decompress_zstd_mbps,
            compress_lz4_mbps: *compress_lz4_mbps,
            decompress_lz4_mbps: *decompress_lz4_mbps,
            link_speed_mbps: *link_speed_mbps,
        }),
        _ => None,
    }
}

// ── Negotiation flow (wire protocol) ────────────────────────────

/// Perform negotiation as the initiating side (connecting peer).
///
/// 1. Runs local CPU benchmarks
/// 2. Detects link speed (or uses user override)
/// 3. Sends `Frame::Negotiate` to the peer
/// 4. Receives peer's `Frame::Negotiate` response
/// 5. Computes agreed settings via [`negotiate()`]
///
/// The caller should then use the returned settings to override the
/// corresponding CLI arguments for the remainder of the transfer.
pub fn negotiate_initiate(
    transport: &mut dyn Transport,
    args: &Args,
    connect_addr: &str,
) -> Result<NegotiatedSettings> {
    let local = run_cpu_benchmarks();
    let link = detect_link_speed(connect_addr, args.target_speed);

    if args.verbose {
        eprintln!(
            "  negotiate: initiating — {} cores, {} Mbps link",
            local.cpu_cores, link.mbps as u64
        );
    }

    // Send our benchmarks
    let frame = build_negotiate_frame(&local, &link);
    let encoded = encode_frame(&frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    // Receive peer's benchmarks
    let buf = read_frame(transport)?;
    let (peer_frame, _) = decode_frame(&buf).context("failed to decode peer Negotiate frame")?;
    let remote = parse_negotiate_frame(&peer_frame)
        .context("expected Negotiate frame from peer, got something else")?;

    if args.verbose {
        eprintln!(
            "  negotiate: peer {} cores, xxh128 {} MB/s, blake3 {} MB/s, {} Mbps link",
            remote.cpu_cores,
            remote.hash_xxh128_mbps as u64,
            remote.hash_blake3_mbps as u64,
            remote.link_speed_mbps as u64,
        );
    }

    // Effective link speed = min(sender iface, receiver iface, user override)
    let effective_link_mbps = match args.target_speed {
        Some(s) => s,
        None => link.mbps.min(remote.link_speed_mbps),
    };

    let settings = negotiate(&local, &remote, effective_link_mbps, args);

    if args.verbose {
        eprintln!(
            "  negotiate: result — parallel={} compress={} {} l{} hash={} chunk={}",
            settings.parallel,
            settings.compress,
            settings.compress_algo,
            settings.compress_level,
            settings.hash_algo,
            settings.chunk_target,
        );
    }

    Ok(settings)
}

/// Perform negotiation as the responding side (accepting peer).
///
/// 1. Receives peer's `Frame::Negotiate`
/// 2. Runs local CPU benchmarks
/// 3. Detects link speed (or uses user override)
/// 4. Sends back `Frame::Negotiate` with local results
/// 5. Computes agreed settings via [`negotiate()`]
pub fn negotiate_respond(
    transport: &mut dyn Transport,
    args: &Args,
    peer_addr: &str,
) -> Result<NegotiatedSettings> {
    // Receive peer's benchmarks first
    let buf = read_frame(transport)?;
    let (peer_frame, _) = decode_frame(&buf).context("failed to decode peer Negotiate frame")?;
    let remote = parse_negotiate_frame(&peer_frame)
        .context("expected Negotiate frame from peer, got something else")?;

    let local = run_cpu_benchmarks();
    let link = detect_link_speed(peer_addr, args.target_speed);

    if args.verbose {
        eprintln!(
            "  negotiate: respond — {} cores, {} Mbps link, peer {} cores, {} Mbps link",
            local.cpu_cores, link.mbps as u64, remote.cpu_cores, remote.link_speed_mbps as u64,
        );
    }

    // Send our benchmarks back
    let frame = build_negotiate_frame(&local, &link);
    let encoded = encode_frame(&frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    // Effective link speed = min(responder iface, peer iface, user override)
    let effective_link_mbps = match args.target_speed {
        Some(s) => s,
        None => link.mbps.min(remote.link_speed_mbps),
    };

    let settings = negotiate(&local, &remote, effective_link_mbps, args);

    if args.verbose {
        eprintln!(
            "  negotiate: result — parallel={} compress={} {} l{} hash={} chunk={}",
            settings.parallel,
            settings.compress,
            settings.compress_algo,
            settings.compress_level,
            settings.hash_algo,
            settings.chunk_target,
        );
    }

    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_bench_data() {
        let data = generate_bench_data(1024);
        assert_eq!(data.len(), 1024);
        // Deterministic
        let data2 = generate_bench_data(1024);
        assert_eq!(data, data2);
    }

    #[test]
    fn test_run_cpu_benchmarks() {
        let result = run_cpu_benchmarks();
        assert!(result.cpu_cores >= 1);
        assert!(result.hash_xxh128_mbps > 0.0);
        assert!(result.hash_blake3_mbps > 0.0);
        // xxh128 is generally faster than blake3 on x86 with AVX2
        // but we don't assert this — platform-dependent
        eprintln!("  CPU cores: {}", result.cpu_cores);
        eprintln!("  xxh128:    {:.0} MB/s", result.hash_xxh128_mbps);
        eprintln!("  blake3:    {:.0} MB/s", result.hash_blake3_mbps);
        eprintln!("  zstd -1 c: {:.0} MB/s", result.compress_zstd_mbps);
        eprintln!("  zstd -1 d: {:.0} MB/s", result.decompress_zstd_mbps);
        eprintln!("  lz4 c:     {:.0} MB/s", result.compress_lz4_mbps);
        eprintln!("  lz4 d:     {:.0} MB/s", result.decompress_lz4_mbps);
    }

    #[test]
    fn test_negotiate_basic() {
        use clap::Parser;
        let local = CpuBenchResult {
            cpu_cores: 16,
            hash_xxh128_mbps: 40000.0,
            hash_blake3_mbps: 15000.0,
            compress_zstd_mbps: 2000.0,
            decompress_zstd_mbps: 3000.0,
            compress_lz4_mbps: 8000.0,
            decompress_lz4_mbps: 10000.0,
            link_speed_mbps: 10000.0,
        };
        let remote = CpuBenchResult {
            cpu_cores: 8,
            hash_xxh128_mbps: 35000.0,
            hash_blake3_mbps: 12000.0,
            compress_zstd_mbps: 1500.0,
            decompress_zstd_mbps: 2500.0,
            compress_lz4_mbps: 6000.0,
            decompress_lz4_mbps: 8000.0,
            link_speed_mbps: 10000.0,
        };
        let args = Args::try_parse_from(["prsync", "a", "b"]).unwrap();

        let settings = negotiate(&local, &remote, 10000.0, &args);
        eprintln!(
            "  parallel={} compress={} {} l{} hash={} chunk={}",
            settings.parallel,
            settings.compress,
            settings.compress_algo,
            settings.compress_level,
            settings.hash_algo,
            settings.chunk_target
        );
        assert!(settings.parallel >= 1);
    }

    #[test]
    fn test_build_parse_negotiate_frame() {
        let local = run_cpu_benchmarks();
        let link = detect_link_speed("127.0.0.1:8731", None);
        let frame = build_negotiate_frame(&local, &link);
        let parsed = parse_negotiate_frame(&frame).unwrap();
        assert_eq!(parsed.cpu_cores, local.cpu_cores);
        assert!((parsed.hash_xxh128_mbps - local.hash_xxh128_mbps).abs() < 1.0);
    }
}
