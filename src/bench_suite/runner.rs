//! Benchmark runner — creates a loopback connection, transfers a test
//! file, and measures throughput for a single configuration.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::bench_suite::{generate_bench_data, BenchConfig, BenchResult};
use crate::compress::{self, CompressionAlgo, CompressionLevel, Compressor};
use crate::io::mmap_io::MappedFile;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::Frame;
use crate::transfer::proto::manifest::build_file_manifest;
use crate::transfer::transport::{ConnType, Transport};
use crate::transfer::workpool::WorkPool;

/// Run a single benchmark and return the result.
///
/// When `runs > 1`, the benchmark is repeated that many times and the
/// result contains the mean throughput plus standard deviation.
pub fn run_bench(config: &BenchConfig, runs: usize) -> BenchResult {
    run_bench_repeated(config, runs)
}

/// Internal: run `runs` iterations and aggregate.
fn run_bench_repeated(config: &BenchConfig, runs: usize) -> BenchResult {
    let file_size = config.file_size;
    let mut wire_vals = Vec::with_capacity(runs);
    let mut apparent_vals = Vec::with_capacity(runs);
    let mut first_error: Option<String> = None;
    let mut last_stats: Option<BenchStats> = None;

    for i in 0..runs {
        let result = if config.parallel > 1 {
            run_bench_inner_parallel(config)
        } else {
            run_bench_inner(config)
        };
        match result {
            Ok(stats) => {
                let t = stats.transfer_time.as_secs_f64();
                let wire_mbps = if t > 0.0 {
                    stats.bytes_sent as f64 / t / 1_048_576.0
                } else {
                    0.0
                };
                let apparent_mbps = if t > 0.0 {
                    file_size as f64 / t / 1_048_576.0
                } else {
                    0.0
                };
                wire_vals.push(wire_mbps);
                apparent_vals.push(apparent_mbps);
                last_stats = Some(stats);
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if first_error.is_none() {
                    first_error = Some(msg);
                } else if runs > 1 {
                    eprintln!("  retry {}/{} failed: {e:#}", i + 1, runs);
                }
                // Push zeros so the run count stays consistent
                wire_vals.push(0.0);
                apparent_vals.push(0.0);
            }
        }
    }

    let n = wire_vals.len();
    let (mean_wire, std_wire) = mean_std(&wire_vals);
    let (mean_apparent, std_apparent) = mean_std(&apparent_vals);
    let stats = last_stats.unwrap_or(BenchStats {
        transfer_time: Default::default(),
        bytes_sent: 0,
        chunks_sent: 0,
    });

    BenchResult {
        config: config.clone(),
        throughput_mbps: mean_wire,
        throughput_gbps: mean_wire * 8.0 / 1000.0,
        apparent_throughput_mbps: mean_apparent,
        apparent_throughput_gbps: mean_apparent * 8.0 / 1000.0,
        transfer_time: stats.transfer_time,
        chunks_sent: stats.chunks_sent,
        bytes_sent: stats.bytes_sent,
        n_runs: n,
        throughput_std_mbps: std_wire,
        apparent_throughput_std_mbps: std_apparent,
        error: first_error,
    }
}

/// Compute mean and population stddev of a slice.
fn mean_std(vals: &[f64]) -> (f64, f64) {
    let n = vals.len() as f64;
    if n == 0.0 {
        return (0.0, 0.0);
    }
    let mean = vals.iter().sum::<f64>() / n;
    if n < 2.0 {
        return (mean, 0.0);
    }
    let variance = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, variance.sqrt())
}

struct BenchStats {
    transfer_time: std::time::Duration,
    bytes_sent: u64,
    chunks_sent: usize,
}

fn run_bench_inner(config: &BenchConfig) -> Result<BenchStats> {
    // ── Create temp file ─────────────────────────────────────────
    let dir = select_temp_dir()?;
    let src_path = dir.path().join("src.dat");
    let dst_path = dir.path().join("dst.dat");
    let data = generate_bench_data(config.file_size, config.data_pattern);
    std::fs::write(&src_path, &data)?;

    // ── Determine chunk target size ──────────────────────────────
    let target_size = adaptive_chunk_size(config.file_size);

    // ── Build manifest (chunk + hash) ────────────────────────────
    let manifest = build_file_manifest(&src_path, target_size)?;
    let _total_chunks = manifest.chunks.len();

    // ── Create compressor if needed ──────────────────────────────
    let compressor: Option<Box<dyn Compressor + Sync>> = match config.compression {
        Some((algo, level)) => Some(compress::create_compressor(
            algo,
            CompressionLevel::clamp(algo, level),
        )),
        None => None,
    };
    let use_compress = compressor.is_some();

    // ── Create transport pair ────────────────────────────────────
    let t0 = Instant::now();

    let (mut sender_transport, receiver_transport) = match config.transport {
        ConnType::Tcp => create_tcp_pair()?,
        ConnType::Tls => create_tls_pair()?,
        ConnType::Quic => create_quic_pair()?,
    };

    // ── Spawn receiver thread ───────────────────────────────────
    let dst_path_clone = dst_path.clone();
    let manifest_for_receiver = manifest.clone();
    let (recv_algo, recv_level) = match config.compression {
        Some((a, l)) => (a, l),
        None => (CompressionAlgo::Lz4, 1), // dummy — unused when compress=false
    };
    let compressor_for_receiver: Option<Box<dyn Compressor + Sync>> = match compressor {
        Some(ref _comp) => {
            // Re-create: Compressor is cheap to construct
            Some(compress::create_compressor(
                config.compression.unwrap().0,
                CompressionLevel::clamp(
                    config.compression.unwrap().0,
                    config.compression.unwrap().1,
                ),
            ))
        }
        None => None,
    };
    let receiver_handle = std::thread::spawn(move || {
        let result = receive_bench_file(
            receiver_transport,
            &dst_path_clone,
            &manifest_for_receiver,
            use_compress,
            recv_algo,
            recv_level,
            compressor_for_receiver,
        );
        if let Err(ref e) = result {
            eprintln!("  [receiver error] {e:#}");
        }
        result
    });

    // ── Send Hello ───────────────────────────────────────────────
    let hello = Frame::Hello {
        version: crate::transfer::proto::frame::PROTOCOL_VERSION,
        capabilities: vec!["bench-v1".to_string(), "mothcdc".to_string()],
    };
    let hello_enc = encode_frame(&hello)?;
    sender_transport.write_all(&hello_enc)?;
    sender_transport.flush()?;

    // ── Send file manifest ──────────────────────────────────────
    let manifest_frame = Frame::FileManifest(manifest.clone());
    let manifest_enc = encode_frame(&manifest_frame)?;
    sender_transport.write_all(&manifest_enc)?;
    sender_transport.flush()?;

    // ── Read ChunkRequest (receiver asks for all chunks since
    //     destination doesn't exist) ─────────────────────────────
    let mut len_buf = [0u8; 4];
    sender_transport.read_exact(&mut len_buf)?;
    let req_len = u32::from_le_bytes(len_buf) as usize;
    let mut req_buf = vec![0u8; req_len + 4];
    req_buf[..4].copy_from_slice(&len_buf);
    sender_transport.read_exact(&mut req_buf[4..])?;
    let (req_frame, _) = decode_frame(&req_buf)?;
    let requested_hashes = match req_frame {
        Frame::ChunkRequest { chunk_hashes } => chunk_hashes,
        Frame::Complete { .. } => Vec::new(),
        _ => anyhow::bail!("unexpected frame: {:?}", req_frame.name()),
    };

    if requested_hashes.is_empty() {
        // No chunks to send — send Complete and finish
        let complete = Frame::Complete { status: 0 };
        let complete_enc = encode_frame(&complete)?;
        sender_transport.write_all(&complete_enc)?;
        sender_transport.flush()?;
        return Ok(BenchStats {
            transfer_time: t0.elapsed(),
            bytes_sent: 0,
            chunks_sent: 0,
        });
    }

    // ── Send chunks ─────────────────────────────────────────────
    // Memory-map source for zero-copy access
    let src_file = MappedFile::open(&src_path)?;
    let src_data = src_file.as_slice();

    // Build hash → chunk info map
    let hash_to_chunk: std::collections::HashMap<
        [u8; 16],
        &crate::transfer::proto::frame::ChunkInfo,
    > = manifest.chunks.iter().map(|c| (c.hash, c)).collect();

    let mut bytes_sent: u64 = 0;

    for hash in &requested_hashes {
        let info = hash_to_chunk
            .get(hash)
            .ok_or_else(|| anyhow::anyhow!("unknown chunk hash"))?;

        let start = info.offset as usize;
        let end = start + info.length as usize;
        let chunk_data = &src_data[start..end];

        if let Some(ref comp) = compressor {
            let compressed = comp.compress(chunk_data);
            let frame_len = 1 + 8 + 4 + 16 + compressed.len();
            bytes_sent += compressed.len() as u64;

            let mut hdr = [0u8; 33];
            hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
            hdr[4] = 0x12;
            hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
            hdr[13..17].copy_from_slice(&info.length.to_le_bytes());
            hdr[17..33].copy_from_slice(&info.hash);

            sender_transport.write_all(&hdr)?;
            sender_transport.write_all(&compressed)?;
        } else {
            let frame_len = 1 + 8 + 4 + 16 + info.length;
            bytes_sent += info.length as u64;

            let mut hdr = [0u8; 33];
            hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
            hdr[4] = 0x04;
            hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
            hdr[13..17].copy_from_slice(&info.length.to_le_bytes());
            hdr[17..33].copy_from_slice(&info.hash);

            sender_transport.write_all(&hdr)?;
            sender_transport.write_all(chunk_data)?;
        }
    }
    sender_transport.flush()?;

    // ── Read Complete from receiver ─────────────────────────────
    let mut len_buf = [0u8; 4];
    sender_transport.read_exact(&mut len_buf)?;
    let resp_len = u32::from_le_bytes(len_buf) as usize;
    let mut resp_buf = vec![0u8; resp_len + 4];
    resp_buf[..4].copy_from_slice(&len_buf);
    sender_transport.read_exact(&mut resp_buf[4..])?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;
    match resp_frame {
        Frame::Complete { status } => {
            if status != 0 {
                anyhow::bail!("receiver reported error status: {status}");
            }
        }
        _ => anyhow::bail!("expected Complete, got {:?}", resp_frame.name()),
    }

    sender_transport.close().ok();

    let elapsed = t0.elapsed();

    // Wait for receiver
    receiver_handle.join().expect("receiver thread panicked")?;

    Ok(BenchStats {
        transfer_time: elapsed,
        bytes_sent,
        chunks_sent: requested_hashes.len(),
    })
}

// ── Transport creation helpers ──────────────────────────────────

/// Cached self-signed certificate for TLS/QUIC benchmark transport pairs.
/// Generated once and reused to avoid expensive rcgen key generation
/// on every benchmark iteration.
static BENCH_CERT: std::sync::OnceLock<BenchCert> = std::sync::OnceLock::new();

struct BenchCert {
    cert_pem: String,
    key_pem: String,
}

fn get_bench_cert() -> &'static BenchCert {
    BENCH_CERT.get_or_init(|| {
        let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()])
            .expect("failed to generate benchmark cert");
        BenchCert {
            cert_pem: cert.cert.pem(),
            key_pem: cert.key_pair.serialize_pem(),
        }
    })
}

/// A connected (sender, receiver) transport pair.
type TransportPair = (Box<dyn Transport>, Box<dyn Transport>);

/// Create a pair of connected TCP transports (sender, receiver).
fn create_tcp_pair() -> Result<TransportPair> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    let receiver_handle: std::thread::JoinHandle<Result<Box<dyn Transport>>> =
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().context("TCP accept failed")?;
            stream.set_nodelay(true)?;
            let transport = crate::transfer::transport::tcp::TcpTransport::from_stream(stream);
            Ok(Box::new(transport) as Box<dyn Transport>)
        });

    // Sender connects
    let stream = TcpStream::connect(addr)?;
    stream.set_nodelay(true)?;
    let sender = Box::new(crate::transfer::transport::tcp::TcpTransport::from_stream(
        stream,
    )) as Box<dyn Transport>;

    let receiver = receiver_handle
        .join()
        .expect("TCP accept thread panicked")?;
    Ok((sender, receiver))
}

/// Create a pair of connected TLS transports.
fn create_tls_pair() -> Result<(Box<dyn Transport>, Box<dyn Transport>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    // Use cached self-signed cert to avoid expensive key generation per test
    let bench_cert = get_bench_cert();

    let receiver_handle: std::thread::JoinHandle<Result<Box<dyn Transport>>> =
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().context("TLS accept failed")?;
            stream.set_nodelay(true)?;
            let tls = crate::transfer::transport::tls::accept_tls(
                stream,
                bench_cert.cert_pem.as_bytes(),
                bench_cert.key_pem.as_bytes(),
            )
            .context("TLS handshake failed")?;
            Ok(Box::new(tls) as Box<dyn Transport>)
        });

    // Sender connects with TOFU (trust on first use)
    let sender = Box::new(
        crate::transfer::transport::tls::TlsTransport::connect(
            &addr.ip().to_string(),
            addr.port(),
            None, // trust on first use
        )
        .context("TLS connect failed")?,
    ) as Box<dyn Transport>;

    let receiver = receiver_handle
        .join()
        .expect("TLS accept thread panicked")?;
    Ok((sender, receiver))
}

/// Create a pair of connected QUIC transports.
fn create_quic_pair() -> Result<(Box<dyn Transport>, Box<dyn Transport>)> {
    use crate::transfer::transport::quic::{build_limits, QuicConfig as QC, QuicEndpoint};

    // Use cached self-signed cert
    let bench_cert = get_bench_cert();

    let quic_cfg = QC {
        mtu: 9000,
        stream_window: 8 * 1024 * 1024,
        conn_window: 32 * 1024 * 1024,
        idle_timeout: Some(std::time::Duration::from_secs(5)),
        flush_threshold: 64 * 1024 * 1024, // 64 MiB — larger than any single sender's data
    };

    let limits = build_limits(&quic_cfg)?;

    let rt = crate::transfer::transport::quic::quic_runtime();

    let (sender_transport, receiver_transport) = rt.block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Server endpoint — bind to random port, use PEM cert/key strings
        // (same approach as accept_quic() and the unit test — avoids
        //  the deprecated tls_rustls::from() wrapper).
        let mut server = s2n_quic::Server::builder()
            .with_tls((bench_cert.cert_pem.as_str(), bench_cert.key_pem.as_str()))
            .context("server TLS")?
            .with_io("127.0.0.1:0")
            .context("server IO")?
            .with_limits(limits)
            .context("server limits")?
            .start()
            .context("server start")?;

        let server_addr = server.local_addr().context("server local_addr")?;

        // Client endpoint — trust the self-signed cert via PEM string
        let client = s2n_quic::Client::builder()
            .with_tls(bench_cert.cert_pem.as_str())
            .context("client TLS")?
            .with_io("0.0.0.0:0")
            .context("client IO")?
            .with_limits(limits)
            .context("client limits")?
            .start()
            .context("client start")?;

        // Connect client → server (lazy future — must be polled concurrently)
        let connect = s2n_quic::client::Connect::new(server_addr).with_server_name("prsync");
        let client_connecting = client.connect(connect);

        // Drive both sides concurrently: client must send Initial before
        // server can accept, but both must complete the handshake together.
        let (mut server_connection, mut client_connection) = tokio::try_join!(
            async { server.accept().await.context("server accept") },
            async { client_connecting.await.context("client connect") },
        )?;

        let server_handle = server_connection.handle();
        let client_handle = client_connection.handle();
        let peer = server_connection.remote_addr()?.to_string();

        // Open client stream (with signal byte)
        let client_stream = client_connection
            .open_bidirectional_stream()
            .await
            .context("client open stream")?;
        let (client_recv, mut client_send) = client_stream.split();
        client_send.write_all(&[0u8]).await.ok(); // signal byte

        // Accept server stream (read signal byte)
        let server_stream = server_connection
            .accept_bidirectional_stream()
            .await
            .context("server accept stream")?
            .context("server stream closed before accept")?;
        let (mut server_recv, _server_send) = server_stream.split();
        let mut signal = [0u8; 1];
        let _ = server_recv.read_exact(&mut signal).await; // read signal

        // Build transports
        let sender = crate::transfer::transport::quic::QuicTransport::from_parts(
            QuicEndpoint::Client(client),
            client_handle,
            client_send,
            client_recv,
            format!("127.0.0.1:{}", server_addr.port()),
            quic_cfg.flush_threshold,
            None,
        );

        let receiver = crate::transfer::transport::quic::QuicTransport::from_parts(
            QuicEndpoint::Server(server),
            server_handle,
            _server_send,
            server_recv,
            peer,
            quic_cfg.flush_threshold,
            None,
        );

        Ok::<_, anyhow::Error>((
            Box::new(sender) as Box<dyn Transport>,
            Box::new(receiver) as Box<dyn Transport>,
        ))
    })?;

    Ok((sender_transport, receiver_transport))
}

// ── Receiver logic ──────────────────────────────────────────────

/// Receive a benchmark file from the sender.
fn receive_bench_file(
    mut transport: Box<dyn Transport>,
    dest: &std::path::Path,
    manifest: &crate::transfer::proto::frame::FileInfo,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
    _compressor: Option<Box<dyn Compressor + Sync>>,
) -> Result<()> {
    // ── Read Hello ──────────────────────────────────────────────
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .map_err(|e| anyhow::anyhow!("receiver: failed to read Hello length: {e}"))?;
    let hello_len = u32::from_le_bytes(len_buf) as usize;
    let mut hello_buf = vec![0u8; hello_len + 4];
    hello_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut hello_buf[4..])
        .map_err(|e| anyhow::anyhow!("receiver: failed to read Hello payload: {e}"))?;
    let (_hello_frame, _) = decode_frame(&hello_buf)
        .map_err(|e| anyhow::anyhow!("receiver: failed to decode Hello: {e}"))?;
    eprintln!("  [receiver] Hello OK");

    // ── Read FileManifest ──────────────────────────────────────
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .map_err(|e| anyhow::anyhow!("receiver: failed to read manifest length: {e}"))?;
    let man_len = u32::from_le_bytes(len_buf) as usize;
    let mut man_buf = vec![0u8; man_len + 4];
    man_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut man_buf[4..])
        .map_err(|e| anyhow::anyhow!("receiver: failed to read manifest payload: {e}"))?;
    let (man_frame, _) = decode_frame(&man_buf)
        .map_err(|e| anyhow::anyhow!("receiver: failed to decode manifest: {e}"))?;
    match man_frame {
        Frame::FileManifest(_) => { /* OK, we already have the manifest */ }
        other => anyhow::bail!("expected FileManifest, got: {:?}", other.name()),
    }
    eprintln!("  [receiver] Manifest OK");

    // ── Send ChunkRequest with all chunk hashes ─────────────────
    let all_hashes: Vec<[u8; 16]> = manifest.chunks.iter().map(|c| c.hash).collect();
    let chunk_req = Frame::ChunkRequest {
        chunk_hashes: all_hashes,
    };
    let req_encoded = encode_frame(&chunk_req)?;
    transport
        .write_all(&req_encoded)
        .map_err(|e| anyhow::anyhow!("receiver: failed to send ChunkRequest: {e}"))?;
    transport.flush()?;
    eprintln!(
        "  [receiver] Sent ChunkRequest ({} hashes)",
        manifest.chunks.len()
    );

    // ── Read chunk frames ──────────────────────────────────────
    // We know exactly how many chunks to expect: the receiver requested
    // all chunk hashes and the sender sends exactly that many.  Loop
    // for a known count rather than until EOF to avoid a deadlock
    // (sender waits for Complete, receiver waits for EOF — never happens
    // because sender never half-closes the write side).
    //
    // Write received data to destination via PositionalWriter (uses
    // pwrite64 — single syscall per chunk).
    let writer = crate::io::positional::PositionalWriter::new(dest, manifest.size)?;
    let mut recv_buf = vec![0u8; 8 * 1024 * 1024 + 64];
    let mut chunks_received = 0usize;
    let expected_chunks = manifest.chunks.len();

    // Work pool for parallel decompression (when compression is enabled)
    let pool: Option<WorkPool> = if compress {
        let n = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Some(WorkPool::new(n))
    } else {
        None
    };
    let pool_ref = pool.as_ref();
    let writer = Arc::new(writer);
    let pending: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));

    for _ in 0..expected_chunks {
        // Read 4-byte length prefix
        let mut len_buf = [0u8; 4];
        transport.read_exact(&mut len_buf)
            .map_err(|e| anyhow::anyhow!("receiver: failed to read chunk length @ chunk {chunks_received}/{expected_chunks}: {e}"))?;
        let frame_len =
            crate::transfer::proto::codec::check_frame_len(u32::from_le_bytes(len_buf) as usize)?;

        // `recv_buf` is zeroed once up front and only [..frame_len] is live, so
        // there is no uninitialised window here that would need set_len.
        if frame_len > recv_buf.len() {
            recv_buf.resize(frame_len, 0);
        }
        transport.read_exact(&mut recv_buf[..frame_len])
            .map_err(|e| anyhow::anyhow!("receiver: failed to read chunk payload (frame_len={frame_len}) @ chunk {chunks_received}/{expected_chunks}: {e}"))?;
        let buf: &[u8] = &recv_buf[..frame_len];
        if buf.len() < 29 {
            anyhow::bail!("truncated chunk frame from peer: {} bytes", buf.len());
        }

        let tag = buf[0];
        match tag {
            0x04 => {
                let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                let data = &buf[29..];
                writer.write_at_pwrite(offset, data)?;
                chunks_received += 1;
            }
            0x12 => {
                let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                let uncompressed_length = u32::from_le_bytes(buf[9..13].try_into().unwrap());
                let compressed = buf[29..].to_vec(); // owned copy
                if let Some(p) = pool_ref {
                    // Offload decompress+write to work pool
                    let w = Arc::clone(&writer);
                    let pend = Arc::clone(&pending);
                    let pend_for_task = Arc::clone(&pend); // clone for the closure
                    let algo = compress_algo;
                    let level = compress_level;
                    p.execute_async(move || {
                        let comp =
                            compress::create_compressor(algo, CompressionLevel::clamp(algo, level));
                        let decompressed = match comp.decompress(&compressed) {
                            Some(d) => d,
                            None => {
                                eprintln!("decompression failed @ {offset}");
                                pend_for_task.fetch_sub(1, Ordering::Release);
                                return;
                            }
                        };
                        if decompressed.len() != uncompressed_length as usize {
                            eprintln!("size mismatch @ {offset}");
                            pend_for_task.fetch_sub(1, Ordering::Release);
                            return;
                        }
                        if let Err(e) = w.write_at_pwrite(offset, &decompressed) {
                            eprintln!("pwrite failed @ {offset}: {e}");
                        }
                        pend_for_task.fetch_sub(1, Ordering::Release);
                    })
                    .map_err(|_| anyhow::anyhow!("pool submit failed"))?;
                    pend.fetch_add(1, Ordering::Release);
                } else {
                    anyhow::bail!("compressed chunk but no compressor");
                }
                chunks_received += 1;
            }
            _ => anyhow::bail!("unexpected frame tag: 0x{tag:02x}"),
        }
    }

    // Wait for all in-flight decompress tasks to complete
    if pool_ref.is_some() {
        // Drain the pool: after pending hits 0, also wait for workers to
        // finish dropping their Arc clones by yielding a full timeslice.
        while pending.load(Ordering::Acquire) > 0 {
            std::thread::yield_now();
        }
        // Give workers one more chance to drop Arc clones before we
        // attempt the write+finalize below.
        std::thread::yield_now();
    }

    if chunks_received != expected_chunks {
        anyhow::bail!(
            "received {} of {} chunks (expected {})",
            chunks_received,
            expected_chunks,
            manifest.chunks.len(),
        );
    }

    // writer is Arc<PositionalWriter>; finalize takes &self, no unwrap needed.
    writer.finalize()?;

    // ── Send Complete ──────────────────────────────────────────
    let complete = Frame::Complete { status: 0 };
    let encoded = encode_frame(&complete)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    transport.close().ok();
    eprintln!("  [receiver] Done ({} chunks)", chunks_received);
    Ok(())
}

/// Adaptive chunk target size based on file size.
fn adaptive_chunk_size(file_size: u64) -> u64 {
    if file_size <= 16 * 1024 * 1024 {
        16 * 1024 // 16 KiB
    } else if file_size <= 256 * 1024 * 1024 {
        64 * 1024 // 64 KiB
    } else if file_size <= 1024 * 1024 * 1024 {
        256 * 1024 // 256 KiB
    } else {
        1024 * 1024 // 1 MiB
    }
}

/// Select a temp directory with sufficient space.
///
/// Tries /dev/shm (tmpfs, usually large), then /var/tmp, then default.
fn select_temp_dir() -> Result<tempfile::TempDir> {
    // Try /dev/shm first (usually 50% of RAM, exec-enabled)
    let shm_path = std::path::Path::new("/dev/shm");
    if shm_path.exists() {
        match tempfile::tempdir_in(shm_path) {
            Ok(dir) => return Ok(dir),
            Err(_) => { /* fall through */ }
        }
    }

    // Try /var/tmp (larger, usually more space than /tmp)
    let var_tmp = std::path::Path::new("/var/tmp");
    if var_tmp.exists() {
        match tempfile::tempdir_in(var_tmp) {
            Ok(dir) => return Ok(dir),
            Err(_) => { /* fall through */ }
        }
    }

    // Fallback to default (TMPDIR, /tmp)
    tempfile::tempdir().context("failed to create temp dir")
}

// ── Multi-connection benchmark ──────────────────────────────────

/// Creates N transport pairs for multi-connection benchmarks.
fn create_transport_pairs(conn_type: ConnType, count: usize) -> Result<Vec<TransportPair>> {
    let mut pairs = Vec::with_capacity(count);
    for _ in 0..count {
        pairs.push(match conn_type {
            ConnType::Tcp => create_tcp_pair()?,
            ConnType::Tls => create_tls_pair()?,
            ConnType::Quic => create_quic_pair()?,
        });
    }
    Ok(pairs)
}

/// Multi-connection benchmark: creates `parallel` transport pairs,
/// uses first as control, rest as data.  Chunks are distributed
/// round-robin across data connections and transferred in parallel.
///
/// Architecture:
///   Control pair  → Hello + Manifest + ChunkRequest + Complete
///   Data pairs    → Hello + [chunk batch] + close
///   Receiver threads write to shared file via pwrite64 (thread-safe).
fn run_bench_inner_parallel(config: &BenchConfig) -> Result<BenchStats> {
    // ── Setup (not timed) ────────────────────────────────────────
    let dir = select_temp_dir()?;
    let src_path = dir.path().join("src.dat");
    let dst_path = dir.path().join("dst.dat");
    let file_data = generate_bench_data(config.file_size, config.data_pattern);
    std::fs::write(&src_path, &file_data)?;
    let target_size = adaptive_chunk_size(config.file_size);
    let manifest = build_file_manifest(&src_path, target_size)?;
    let file_size = manifest.size;

    let use_compress = config.compression.is_some();
    let (compress_algo, compress_level) = match config.compression {
        Some((a, l)) => (a, l),
        None => (CompressionAlgo::Lz4, 1),
    };

    // Share source data via Arc<Vec<u8>> for sender threads
    let src_data: Arc<Vec<u8>> = Arc::new(file_data.clone());

    let t0 = Instant::now();

    // ── Create N transport pairs ─────────────────────────────────
    // First pair = control, rest = data.  config.parallel = data connections.
    let total_conns = config.parallel + 1; // +1 for control
    let all_pairs = create_transport_pairs(config.transport, total_conns)?;
    let mut iter = all_pairs.into_iter();
    let (ctrl_tx, ctrl_rx) = iter.next().unwrap();
    let mut data_txs: Vec<Box<dyn Transport>> = Vec::with_capacity(config.parallel);
    let mut data_rxs: Vec<Box<dyn Transport>> = Vec::with_capacity(config.parallel);
    for (tx, rx) in iter {
        data_txs.push(tx);
        data_rxs.push(rx);
    }
    let num_data = data_txs.len();

    // ── Shared output file via pwrite64 ──────────────────────────
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&dst_path)?;
    file.set_len(file_size)?;
    let writer = Arc::new(crate::io::positional::PositionalWriter::from_file(
        file,
        dst_path.display().to_string(),
    )?);

    // Shared decompression pool (wrapped in Option<Arc<>> for thread safety)
    let pool: Option<Arc<WorkPool>> = if use_compress {
        let nw = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Some(Arc::new(WorkPool::new(nw)))
    } else {
        None
    };
    let pending = Arc::new(AtomicU64::new(0));

    // ── Pre-encode Hello frame ───────────────────────────────────
    let hello_frame = Frame::Hello {
        version: crate::transfer::proto::frame::PROTOCOL_VERSION,
        capabilities: vec!["bench-v1".to_string(), "mothcdc".to_string()],
    };
    let hello_enc = encode_frame(&hello_frame)?;

    // ── Spawn data receiver threads ──────────────────────────────
    // Each: read Hello, then read chunk frames until EOF, decompress+write
    let mut rx_handles = Vec::with_capacity(num_data);
    for rx in data_rxs {
        let w = Arc::clone(&writer);
        let p = Arc::clone(&pending);
        let pool_clone = pool.clone(); // Option<Arc<WorkPool>>
        rx_handles.push(std::thread::spawn(move || -> Result<()> {
            let mut t: Box<dyn Transport> = rx;
            // Read Hello
            let mut lb = [0u8; 4];
            t.read_exact(&mut lb)?;
            let mut hb = vec![0u8; u32::from_le_bytes(lb) as usize + 4];
            hb[..4].copy_from_slice(&lb);
            t.read_exact(&mut hb[4..])?;

            // Read chunk frames until EOF
            let mut recv_buf = vec![0u8; 8 * 1024 * 1024 + 64];
            loop {
                let mut lb = [0u8; 4];
                let rr = t.read_exact(&mut lb);
                match rr {
                    Ok(()) => {}
                    Err(ref e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(ref e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(e) => return Err(anyhow::anyhow!("data rx len: {e}")),
                }
                let frame_len = crate::transfer::proto::codec::check_frame_len(
                    u32::from_le_bytes(lb) as usize,
                )?;
                if frame_len > recv_buf.len() {
                    recv_buf.resize(frame_len, 0);
                }
                t.read_exact(&mut recv_buf[..frame_len])?;
                let buf: &[u8] = &recv_buf[..frame_len];
                if buf.len() < 29 {
                    anyhow::bail!("truncated chunk frame from peer: {} bytes", buf.len());
                }

                match buf[0] {
                    0x04 => {
                        let off = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                        w.write_at_pwrite(off, &buf[29..])?;
                    }
                    0x12 if pool_clone.is_some() => {
                        let off = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                        let ulen = u32::from_le_bytes(buf[9..13].try_into().unwrap());
                        let comp_data = buf[29..].to_vec();
                        let w2 = Arc::clone(&w);
                        let p2 = Arc::clone(&p);
                        let pend_for_task = Arc::clone(&p2); // clone for the closure
                        let a = compress_algo;
                        let l = compress_level;
                        let pool_inner = Arc::clone(pool_clone.as_ref().unwrap());
                        // Count the task before submitting it: the worker may
                        // run and decrement before execute_async returns, and a
                        // u64 counter would wrap to a huge pending backlog.
                        p2.fetch_add(1, Ordering::Release);
                        pool_inner
                            .execute_async(move || {
                                let comp =
                                    compress::create_compressor(a, CompressionLevel::clamp(a, l));
                                match comp.decompress(&comp_data) {
                                    Some(d) if d.len() == ulen as usize => {
                                        let _ = w2.write_at_pwrite(off, &d);
                                    }
                                    _ => eprintln!("decompress fail @ {off}"),
                                }
                                pend_for_task.fetch_sub(1, Ordering::Release);
                            })
                            .ok();
                    }
                    0x12 => anyhow::bail!("compressed chunk no compressor"),
                    _ => anyhow::bail!("bad tag 0x{:02x}", buf[0]),
                }
            }
            Ok(())
        }));
    }

    // ── Send Hello on all data sender transports ─────────────────
    for tx in &mut data_txs {
        tx.write_all(&hello_enc)?;
        tx.flush()?;
    }

    // ── Spawn control receiver thread ────────────────────────────
    // Reads Hello + Manifest, sends ChunkRequest, then waits for Complete.
    // Communicates the requested hashes back via a channel.
    let (hashes_tx, hashes_rx) = std::sync::mpsc::channel::<Vec<[u8; 16]>>();
    let manifest_for_ctrl = manifest.clone();
    // Pre-build the hash list and chunk_index map (before moving manifest_for_ctrl into thread)
    let all_hashes: Vec<[u8; 16]> = manifest_for_ctrl.chunks.iter().map(|c| c.hash).collect();
    let chunk_index: std::collections::HashMap<[u8; 16], (u64, u32)> = manifest_for_ctrl
        .chunks
        .iter()
        .map(|c| (c.hash, (c.offset, c.length)))
        .collect();
    let ctrl_rx_handle = std::thread::spawn(move || -> Result<()> {
        let mut t: Box<dyn Transport> = ctrl_rx;

        // Read Hello
        let mut lb = [0u8; 4];
        t.read_exact(&mut lb)?;
        let mut hb = vec![0u8; u32::from_le_bytes(lb) as usize + 4];
        hb[..4].copy_from_slice(&lb);
        t.read_exact(&mut hb[4..])?;
        let _ = decode_frame(&hb)?;

        // Read Manifest
        let mut lb = [0u8; 4];
        t.read_exact(&mut lb)?;
        let mut mb = vec![0u8; u32::from_le_bytes(lb) as usize + 4];
        mb[..4].copy_from_slice(&lb);
        t.read_exact(&mut mb[4..])?;
        let _ = decode_frame(&mb)?;

        // Send ChunkRequest (all hashes — fresh destination)
        let req = Frame::ChunkRequest {
            chunk_hashes: all_hashes.clone(),
        };
        t.write_all(&encode_frame(&req)?)?;
        t.flush()?;

        // Send hashes to main thread
        hashes_tx
            .send(all_hashes)
            .map_err(|_| anyhow::anyhow!("ctrl rx channel closed"))?;

        // Read Complete
        let mut lb = [0u8; 4];
        t.read_exact(&mut lb)?;
        let mut cb = vec![0u8; u32::from_le_bytes(lb) as usize + 4];
        cb[..4].copy_from_slice(&lb);
        t.read_exact(&mut cb[4..])?;
        let (complete, _) = decode_frame(&cb)?;
        match complete {
            Frame::Complete { status: 0 } => {}
            Frame::Complete { status } => anyhow::bail!("ctrl rx got Complete(status={status})"),
            _ => anyhow::bail!("expected Complete"),
        }
        t.close().ok();
        Ok(())
    });

    // ── Main thread: control send + manifest + get ChunkRequest ─
    let mut ctrl_tx: Box<dyn Transport> = ctrl_tx;
    ctrl_tx.write_all(&hello_enc)?;
    let manifest_frame = Frame::FileManifest(manifest);
    ctrl_tx.write_all(&encode_frame(&manifest_frame)?)?;
    ctrl_tx.flush()?;

    let requested_hashes = hashes_rx.recv()?;

    if requested_hashes.is_empty() {
        // No chunks to send — complete immediately
        ctrl_tx.write_all(&encode_frame(&Frame::Complete { status: 0 })?)?;
        ctrl_tx.flush()?;
        ctrl_tx.close().ok();
        drop(ctrl_tx);
        if let Err(e) = ctrl_rx_handle.join().expect("ctrl rx panicked") {
            anyhow::bail!("control receiver (early): {e:#}");
        }
        // Close data senders
        for mut tx in data_txs {
            tx.close().ok();
        }
        // Drain empty receiver threads
        for h in rx_handles {
            if let Err(e) = h.join().expect("data rx panicked") {
                anyhow::bail!("data receiver (early): {e:#}");
            }
        }
        return Ok(BenchStats {
            transfer_time: t0.elapsed(),
            bytes_sent: 0,
            chunks_sent: 0,
        });
    }

    // ── Map requested hashes to (offset,length) and split into batches ─
    let chunks_sent = requested_hashes.len();
    let mut bytes_sent: u64 = 0;

    let mut data_batches: Vec<Vec<([u8; 16], u64, u32)>> = vec![Vec::new(); num_data];
    for (i, hash) in requested_hashes.iter().enumerate() {
        if let Some(&(off, len)) = chunk_index.get(hash) {
            data_batches[i % num_data].push((*hash, off, len));
        }
    }

    // ── Spawn data sender threads ────────────────────────────────
    let mut tx_handles = Vec::with_capacity(num_data);
    for (i, tx) in data_txs.into_iter().enumerate() {
        let batch = std::mem::take(&mut data_batches[i]);
        let src = Arc::clone(&src_data);
        // Each thread gets its own compressor instance (stateless)
        let comp: Option<Box<dyn Compressor>> = if use_compress {
            Some(compress::create_compressor(
                compress_algo,
                CompressionLevel::clamp(compress_algo, compress_level),
            ))
        } else {
            None
        };

        tx_handles.push(std::thread::spawn(move || -> Result<u64> {
            let mut t: Box<dyn Transport> = tx;
            let mut bytes: u64 = 0;
            let data = src.as_slice();

            for (hash, offset, length) in batch {
                let start = offset as usize;
                let end = start + length as usize;
                let chunk_data = &data[start..end];

                if let Some(ref c) = comp {
                    let compressed = c.compress(chunk_data);
                    let frame_len = 1 + 8 + 4 + 16 + compressed.len();
                    bytes += compressed.len() as u64;
                    let mut hdr = [0u8; 33];
                    hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
                    hdr[4] = 0x12;
                    hdr[5..13].copy_from_slice(&offset.to_le_bytes());
                    hdr[13..17].copy_from_slice(&length.to_le_bytes());
                    hdr[17..33].copy_from_slice(&hash);
                    t.write_all(&hdr)?;
                    t.write_all(&compressed)?;
                } else {
                    let frame_len = 1 + 8 + 4 + 16 + length as usize;
                    bytes += length as u64;
                    let mut hdr = [0u8; 33];
                    hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
                    hdr[4] = 0x04;
                    hdr[5..13].copy_from_slice(&offset.to_le_bytes());
                    hdr[13..17].copy_from_slice(&length.to_le_bytes());
                    hdr[17..33].copy_from_slice(&hash);
                    t.write_all(&hdr)?;
                    t.write_all(chunk_data)?;
                }
            }
            t.flush()?;
            t.close_write()?;
            // forget — skip Drop to avoid RST from close() on a
            // socket that may have buffered TLS control data
            std::mem::forget(t);
            Ok(bytes)
        }));
    }

    // ── Wait for all sender threads ──────────────────────────────
    for (i, h) in tx_handles.into_iter().enumerate() {
        let res = h.join().expect("sender panicked");
        match res {
            Ok(b) => bytes_sent += b,
            Err(e) => anyhow::bail!("data sender {i} failed: {e:#}"),
        }
    }

    // ── Send Complete on control connection ──────────────────────
    ctrl_tx.write_all(&encode_frame(&Frame::Complete { status: 0 })?)?;
    ctrl_tx.flush()?;
    ctrl_tx.close().ok();
    drop(ctrl_tx);

    // ── Wait for decompression pool to drain ──────────────────────
    if pool.is_some() {
        while pending.load(Ordering::Acquire) > 0 {
            std::thread::yield_now();
        }
    }

    // ── Join control receiver ────────────────────────────────────
    if let Err(e) = ctrl_rx_handle.join().expect("ctrl rx panicked") {
        anyhow::bail!("control receiver failed: {e:#}");
    }

    // ── Join data receiver threads ────────────────────────────────
    for (i, h) in rx_handles.into_iter().enumerate() {
        if let Err(e) = h.join().expect("data rx panicked") {
            anyhow::bail!("data receiver {i} failed: {e:#}");
        }
    }

    let elapsed = t0.elapsed();

    // ── Verify integrity ─────────────────────────────────────────
    let dst_data = std::fs::read(&dst_path)?;
    if dst_data.len() != file_size as usize {
        anyhow::bail!(
            "size mismatch: expected {file_size}, got {}",
            dst_data.len()
        );
    }
    if dst_data != file_data {
        anyhow::bail!("data mismatch");
    }

    Ok(BenchStats {
        transfer_time: elapsed,
        bytes_sent,
        chunks_sent,
    })
}
