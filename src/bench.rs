//! Network throughput benchmark (Step 13).
//!
//! Provides `--bench-server` and `--bench-client` modes to measure
//! prsync's native protocol throughput over a network link.
//!
//! # Usage
//!
//! ```text
//! # On server machine (10GbE):
//! prsync --bench-server --bench-size 10G --port 8731
//!
//! # On client machine:
//! prsync --bench-client <server_ip> --port 8731
//! ```
//!
//! The server generates a test file, listens for a client connection,
//! sends the file using the native prsync protocol (chunked, delta),
//! and reports throughput. The client receives the file to a temp dir
//! and also reports throughput.
//!
//! For maximum throughput, ensure jumbo frames are enabled and the
//! prsync binary is built with `-C target-cpu=native` (it is by
//! default via `.cargo/config.toml`).

use std::io::Write;
use std::net::TcpListener;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::cli::args::Args;
use crate::transfer::proto::codec::encode_frame;
use crate::transfer::proto::frame::Frame;
use crate::transfer::transport::Transport;

// ── Size parsing ────────────────────────────────────────────────

/// Parse a human-readable size for --bench-size (e.g. "1G", "500M").
fn parse_bench_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num_part, unit_part) = s.split_at(
        s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()),
    );
    let num: f64 = num_part.parse().ok()?;
    match unit_part.to_uppercase().as_str() {
        "" | "B" => Some(num as u64),
        "K" | "KB" => Some((num * 1024.0) as u64),
        "M" | "MB" => Some((num * 1_048_576.0) as u64),
        "G" | "GB" => Some((num * 1_073_741_824.0) as u64),
        "T" | "TB" => Some((num * 1_099_511_627_776.0) as u64),
        _ => None,
    }
}

/// Generate deterministic test data for the bench file.
fn generate_bench_data(size: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}

/// Read a length-prefixed frame from a transport.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    transport.read_exact(&mut len_buf)?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    transport.read_exact(&mut frame_buf[4..])?;
    Ok(frame_buf)
}

// ── Bench server ────────────────────────────────────────────────

/// Run `prsync --bench-server`.
///
/// 1. Generate a test file of `bench_size` in a temp directory.
/// 2. Listen on the specified port.
/// 3. Accept one connection.
/// 4. Send Hello + send_file() — manifest, chunk request, chunk data, complete.
/// 5. Report throughput (server-side measurement).
pub fn run_bench_server(args: &Args) -> Result<()> {
    let bench_size = args
        .bench_size
        .as_deref()
        .and_then(parse_bench_size)
        .unwrap_or(1u64 << 30); // default 1 GiB

    let port = args.port;
    let listen_addr = format!("0.0.0.0:{port}");

    eprintln!("prsync: bench-server — generating {} test file ...",
        bytes_human(bench_size));

    // ── Generate test file ──────────────────────────────────────
    let dir = tempfile::tempdir().context("failed to create temp dir")?;
    let file_path = dir.path().join("bench_source.dat");

    // Use streaming write for large files to avoid OOM
    {
        let mut file = std::fs::File::create(&file_path)
            .context("failed to create test file")?;
        // Pre-allocate
        file.set_len(bench_size).context("failed to pre-allocate")?;

        // Write in 64 MiB chunks
        let chunk_size: u64 = 64 * 1024 * 1024;
        let mut written: u64 = 0;
        while written < bench_size {
            let remaining = bench_size - written;
            let this_chunk = chunk_size.min(remaining);
            let data = generate_bench_data(this_chunk);
            file.write_all(&data)?;
            written += this_chunk;
        }
    }
    eprintln!("prsync: test file written — {}", bytes_human(bench_size));

    // ── Pre-compute manifest (exclude chunking from network timing) ──
    eprint!("prsync: chunking and hashing ... ");
    let target_size = crate::cli::args::adaptive_target(bench_size);
    let manifest = crate::transfer::proto::manifest::build_file_manifest(
        &file_path, target_size,
    ).context("failed to build manifest")?;
    let total_chunks = manifest.chunks.len();
    eprintln!("{} chunks, avg {:.1} KiB/chunk",
        total_chunks,
        (bench_size as f64 / total_chunks as f64) / 1024.0,
    );

    // ── Listen ──────────────────────────────────────────────────
    let listener = TcpListener::bind(&listen_addr)
        .with_context(|| format!("failed to bind to {listen_addr}"))?;
    eprintln!("prsync: listening on tcp://{}", listen_addr);
    eprintln!("prsync: waiting for client ...");

    let (stream, peer) = listener
        .accept()
        .context("failed to accept connection")?;
    stream.set_nodelay(true)?;
    let mut transport = crate::transfer::transport::tcp::TcpTransport::from_stream(stream);
    eprintln!("prsync: client connected from {}", peer);

    // ── Transfer: send the file ─────────────────────────────────
    // Send Hello first (send_file does not send Hello)
    let hello = Frame::Hello {
        version: 1,
        capabilities: vec!["bench-v1".to_string()],
    };
    let hello_enc = encode_frame(&hello)?;
    transport.write_all(&hello_enc)?;
    transport.flush()?;

    // Use the existing send_file function for the actual file transfer.
    // send_file builds and sends FileManifest, waits for ChunkRequest,
    // sends ChunkData, and waits for Complete.
    let transfer_start = Instant::now();
    let stats = crate::transfer::sender::send_file(
        &mut transport,
        &file_path,
        target_size,
        false,   // compress
        crate::compress::CompressionAlgo::Lz4,
        1,       // compress_level
    )?;
    let elapsed = transfer_start.elapsed();

    // ── Report ──────────────────────────────────────────────────
    let mbps = if elapsed.as_secs_f64() > 0.0 {
        stats.bytes_sent as f64 / elapsed.as_secs_f64() / 1_048_576.0
    } else {
        0.0
    };
    let gbps = mbps * 8.0 / 1000.0;

    eprintln!();
    eprintln!("═══════════════════ Bench Server Report ═══════════════════");
    eprintln!("  File size:     {}", bytes_human(bench_size));
    eprintln!("  Chunks:        {} total, {} sent",
        stats.total_chunks, stats.missing_chunks);
    eprintln!("  Data sent:     {}", bytes_human(stats.bytes_sent));
    eprintln!("  Transfer time: {:.3} s", elapsed.as_secs_f64());
    eprintln!("  Throughput:    {:.1} MB/s ({:.2} Gbps)", mbps, gbps);
    eprintln!("═══════════════════════════════════════════════════════════");

    transport.close().ok();
    Ok(())
}

// ── Bench client ────────────────────────────────────────────────

/// Run `prsync --bench-client <host>`.
///
/// Connects to a bench server, receives the test file to a temp dir,
/// and reports client-side throughput.
pub fn run_bench_client(args: &Args) -> Result<()> {
    let host = args
        .bench_client
        .as_deref()
        .context("--bench-client requires a host argument")?;
    let port = args.port;

    eprintln!("prsync: bench-client — connecting to {host}:{port} ...");

    // ── Connect ─────────────────────────────────────────────────
    let use_tls = !args.no_tls;
    let fingerprint = args
        .fingerprint
        .as_ref()
        .map(|s| hex::decode(s).unwrap_or_default());

    let mut transport: Box<dyn Transport> = if use_tls {
        Box::new(
            crate::transfer::transport::tls::TlsTransport::connect(
                host, port, fingerprint.as_deref(),
            ).context("TLS connection failed")?,
        )
    } else {
        Box::new(
            crate::transfer::transport::tcp::TcpTransport::connect(host, port)
                .context("TCP connection failed")?,
        )
    };
    eprintln!("prsync: connected");

    // ── Receive Hello from server ───────────────────────────────
    let hello_buf = read_frame(&mut *transport)
        .context("failed to read Hello from server")?;
    let (_hello_frame, _) = crate::transfer::proto::codec::decode_frame(&hello_buf)
        .context("failed to decode Hello")?;

    // ── Receive file to temp dir ────────────────────────────────
    let dest_dir = tempfile::tempdir().context("failed to create temp dir")?;
    let dest_path = dest_dir.path().join("bench_dest.dat");

    let transfer_start = Instant::now();
    let stats = crate::transfer::receiver::receive_file(
        &mut *transport,
        &dest_path,
        false,   // compress
        crate::compress::CompressionAlgo::Lz4,
        1,       // compress_level
    )?;
    let elapsed = transfer_start.elapsed();

    // ── Report ──────────────────────────────────────────────────
    let mbps = if elapsed.as_secs_f64() > 0.0 {
        stats.bytes_sent as f64 / elapsed.as_secs_f64() / 1_048_576.0
    } else {
        0.0
    };
    let gbps = mbps * 8.0 / 1000.0;

    eprintln!();
    eprintln!("═══════════════════ Bench Client Report ═══════════════════");
    eprintln!("  File size:     {}", bytes_human(stats.total_bytes));
    eprintln!("  Chunks:        {} total, {} missing",
        stats.total_chunks, stats.missing_chunks);
    eprintln!("  Data received: {}", bytes_human(stats.bytes_sent));
    eprintln!("  Transfer time: {:.3} s", elapsed.as_secs_f64());
    eprintln!("  Throughput:    {:.1} MB/s ({:.2} Gbps)", mbps, gbps);
    eprintln!("═══════════════════════════════════════════════════════════");

    transport.close().ok();
    Ok(())
}

// ── Helpers ─────────────────────────────────────────────────────

fn bytes_human(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", bytes, UNITS[unit_idx])
    } else {
        format!("{:.2} {}", size, UNITS[unit_idx])
    }
}
