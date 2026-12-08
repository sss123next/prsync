//! s2n-quic loopback throughput benchmark — isolates prsync overhead.
//!
//! Modes:
//!   `raw`         — one write_all(64 MiB)                        — baseline
//!   `chunked`     — 740 × write(hdr+data) + finish               — mimics buffered QuicTransport
//!   `blockon`     — each write through block_on, own runtime     — worst-case per-op
//!   `shared-rt`   — like raw but sender+receiver share 1 runtime — tests runtime contention
//!   `duplex`      — writer thread + reader thread on SAME rt     — tests block_on read contention
//!
//! Usage: cargo run --release --bin quic_bench [connections] [mode]

use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use prsync::transfer::transport::quic::{QuicConfig, QuicEndpoint, QuicTransport};
use prsync::transfer::transport::Transport;

const DATA_SIZE: u64 = 64 * 1024 * 1024;
const CHUNK_COUNT: usize = 740;
const CHUNK_DATA_SIZE: usize = (DATA_SIZE as usize).div_ceil(CHUNK_COUNT);

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Raw,
    Chunked,
    BlockOnChunked,
    SharedRt,
    Duplex,    // writer + reader threads on SAME runtime (prsync-like)
    Qt,        // same as duplex but through QuicTransport wrapper
    Dedicated, // each connection gets its OWN server+client runtime
}

impl Mode {
    fn from_str(s: &str) -> Self {
        match s {
            "chunked" => Self::Chunked,
            "blockon" => Self::BlockOnChunked,
            "shared-rt" => Self::SharedRt,
            "duplex" => Self::Duplex,
            "qt" => Self::Qt,
            "dedicated" => Self::Dedicated,
            _ => Self::Raw,
        }
    }
    fn label(&self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Chunked => "chunked",
            Self::BlockOnChunked => "blockon",
            Self::SharedRt => "shared-rt",
            Self::Duplex => "duplex",
            Self::Qt => "qt",
            Self::Dedicated => "dedicated",
        }
    }
}

// ── Server ──────────────────────────────────────────────────────

async fn server_drain(mut connection: s2n_quic::Connection) -> Result<()> {
    let stream = connection
        .accept_bidirectional_stream()
        .await?
        .context("stream closed")?;
    let (mut recv, _send) = stream.split();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = recv.read(&mut buf).await?;
        if n == 0 {
            break;
        }
    }
    Ok(())
}

// ── Client (async) modes ────────────────────────────────────────

async fn client_raw(connection: &mut s2n_quic::Connection) -> Result<u64> {
    let mut stream = connection.open_bidirectional_stream().await?;
    let data = vec![0xABu8; DATA_SIZE as usize];
    let t0 = Instant::now();
    stream.write_all(&data).await?;
    stream.finish()?;
    let elapsed = t0.elapsed();
    let mbps = DATA_SIZE as f64 / elapsed.as_secs_f64() / 1_048_576.0;
    eprintln!(
        "  [raw]     {:.1} MB/s ({:.2} Gbps) [{:.3}s]",
        mbps,
        mbps * 8.0 / 1000.0,
        elapsed.as_secs_f64()
    );
    Ok(DATA_SIZE)
}

async fn client_chunked(connection: &mut s2n_quic::Connection) -> Result<u64> {
    let mut stream = connection.open_bidirectional_stream().await?;
    let raw_data = vec![0xABu8; DATA_SIZE as usize];
    let mut total_bytes = 0u64;

    let t0 = Instant::now();
    for i in 0..CHUNK_COUNT {
        let offset = i * CHUNK_DATA_SIZE;
        let end = (offset + CHUNK_DATA_SIZE).min(DATA_SIZE as usize);
        let chunk_len = end - offset;
        let frame_len = 1 + 8 + 4 + 16 + chunk_len;

        let mut hdr = [0u8; 33];
        hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
        hdr[4] = 0x04;
        hdr[5..13].copy_from_slice(&(offset as u64).to_le_bytes());
        hdr[13..17].copy_from_slice(&(chunk_len as u32).to_le_bytes());

        stream.write_all(&hdr).await?;
        stream.write_all(&raw_data[offset..end]).await?;
        total_bytes += frame_len as u64;
    }
    stream.finish()?;
    let elapsed = t0.elapsed();

    let wire_mib = total_bytes as f64 / 1_048_576.0;
    let mbps = total_bytes as f64 / elapsed.as_secs_f64() / 1_048_576.0;
    eprintln!(
        "  [chunked] {:.1} MB/s ({:.2} Gbps) [{:.3}s] (wire {:.1} MiB)",
        mbps,
        mbps * 8.0 / 1000.0,
        elapsed.as_secs_f64(),
        wire_mib
    );
    Ok(total_bytes)
}

// ── BlockOn mode: separate thread+rt, every write via block_on ──

fn client_blockon_thread(cert_pem: String, server_addr: SocketAddr) -> Result<u64> {
    let rt = tokio::runtime::Runtime::new()?;

    let (_connection, mut stream) = rt.block_on(async {
        let client = s2n_quic::Client::builder()
            .with_tls(cert_pem.as_str())
            .context("client TLS")?
            .with_io("0.0.0.0:0")
            .context("client IO")?
            .start()
            .context("client start")?;

        let connect = s2n_quic::client::Connect::new(server_addr).with_server_name("prsync");
        let mut connection = client.connect(connect).await.context("connect")?;
        let stream = connection
            .open_bidirectional_stream()
            .await
            .context("open stream")?;
        Ok::<_, anyhow::Error>((connection, stream))
    })?;

    let raw_data = vec![0xABu8; DATA_SIZE as usize];
    let mut total_bytes = 0u64;

    let t0 = Instant::now();
    for i in 0..CHUNK_COUNT {
        let offset = i * CHUNK_DATA_SIZE;
        let end = (offset + CHUNK_DATA_SIZE).min(DATA_SIZE as usize);
        let chunk_len = end - offset;
        let frame_len = 1 + 8 + 4 + 16 + chunk_len;

        let mut hdr = [0u8; 33];
        hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
        hdr[4] = 0x04;
        hdr[5..13].copy_from_slice(&(offset as u64).to_le_bytes());
        hdr[13..17].copy_from_slice(&(chunk_len as u32).to_le_bytes());

        rt.block_on(stream.write_all(&hdr))?;
        rt.block_on(stream.write_all(&raw_data[offset..end]))?;
        total_bytes += frame_len as u64;
    }

    stream.finish()?;
    let elapsed = t0.elapsed();

    let wire_mib = total_bytes as f64 / 1_048_576.0;
    let mbps = total_bytes as f64 / elapsed.as_secs_f64() / 1_048_576.0;
    eprintln!(
        "  [blockon] {:.1} MB/s ({:.2} Gbps) [{:.3}s] (wire {:.1} MiB)",
        mbps,
        mbps * 8.0 / 1000.0,
        elapsed.as_secs_f64(),
        wire_mib
    );
    Ok(total_bytes)
}

// ── Duplex mode: writer + reader threads sharing 1 runtime ──
//
// This exactly matches prsync's architecture:
//   - Writer thread does block_on(send.write_all(64 MiB))
//   - Reader thread does block_on(recv.read(buf)) until EOF
//   - Both on the SAME runtime
//
// The writer and reader use DIFFERENT halves of the QUIC connection:
//   writer → client_send  → [QUIC] → server_recv → reader

fn run_duplex(parallel: usize) -> Result<()> {
    eprintln!("\n=== s2n-quic: mode=duplex connections={} ===", parallel);

    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    // ONE runtime for everything (sender I/O + receiver I/O + block_on threads)
    let rt = Arc::new(tokio::runtime::Runtime::new()?);

    // Create endpoints and connections inside block_on
    let pairs: Vec<(
        s2n_quic::stream::SendStream,
        s2n_quic::stream::ReceiveStream,
    )> = rt.block_on(async {
        let mut server = s2n_quic::Server::builder()
            .with_tls((cert_pem.as_str(), key_pem.as_str()))
            .context("server TLS")?
            .with_io("127.0.0.1:0")
            .context("server IO")?
            .start()
            .context("server start")?;

        let server_addr = server.local_addr()?;
        eprintln!("  [server] listening on {server_addr}");

        let client = s2n_quic::Client::builder()
            .with_tls(cert_pem.as_str())
            .context("client TLS")?
            .with_io("0.0.0.0:0")
            .context("client IO")?
            .start()
            .context("client start")?;

        let mut pairs = Vec::new();
        for _ in 0..parallel {
            let connect = s2n_quic::client::Connect::new(server_addr).with_server_name("prsync");
            let client_connecting = client.connect(connect);

            let (mut server_conn, mut client_conn) = tokio::try_join!(
                async { server.accept().await.context("server accept") },
                async { client_connecting.await.context("client connect") },
            )?;

            let client_stream = client_conn.open_bidirectional_stream().await?;
            let (_client_recv, client_send) = client_stream.split();

            let server_stream = server_conn
                .accept_bidirectional_stream()
                .await?
                .context("server stream")?;
            let (server_recv, _server_send) = server_stream.split();

            pairs.push((client_send, server_recv));
        }

        eprintln!("  [setup] {} connections ready", pairs.len());
        Ok::<_, anyhow::Error>(pairs)
    })?;

    let t0 = Instant::now();
    let mut handles = Vec::new();

    for (i, (client_send, server_recv)) in pairs.into_iter().enumerate() {
        let rt = rt.clone();

        // Writer thread: sends 64 MiB
        let rt_w = rt.clone();
        let w_handle = std::thread::spawn(move || -> Result<u64> {
            let mut send = client_send;
            let data = vec![0xABu8; DATA_SIZE as usize];
            let t0 = Instant::now();
            rt_w.block_on(send.write_all(&data))?;
            send.finish()?;
            let elapsed = t0.elapsed();
            let mbps = DATA_SIZE as f64 / elapsed.as_secs_f64() / 1_048_576.0;
            eprintln!(
                "  [writer {i}] {:.1} MB/s [{:.3}s]",
                mbps,
                elapsed.as_secs_f64()
            );
            Ok(DATA_SIZE)
        });

        // Reader thread: reads until EOF
        let rt_r = rt.clone();
        let r_handle = std::thread::spawn(move || -> Result<u64> {
            let mut recv = server_recv;
            let mut buf = vec![0u8; 256 * 1024];
            let mut total = 0u64;
            loop {
                let n = rt_r.block_on(recv.read(&mut buf))?;
                if n == 0 {
                    break;
                } // EOF
                total += n as u64;
            }
            let elapsed = t0.elapsed();
            let mbps = total as f64 / elapsed.as_secs_f64() / 1_048_576.0;
            eprintln!(
                "  [reader {i}] {:.1} MB/s [{:.3}s]",
                mbps,
                elapsed.as_secs_f64()
            );
            Ok(total)
        });

        handles.push((w_handle, r_handle));
    }

    // ── Join all threads ──────────────────────────────────────
    let mut total_bytes = 0u64;
    let mut errors = 0usize;
    for (i, (wh, rh)) in handles.into_iter().enumerate() {
        match wh.join() {
            Ok(Ok(b)) => total_bytes += b,
            Ok(Err(e)) => {
                eprintln!("  [writer {i}] error: {e:#}");
                errors += 1;
            }
            Err(_) => {
                eprintln!("  [writer {i}] panic");
                errors += 1;
            }
        }
        match rh.join() {
            Ok(Ok(_)) => { /* reader reports */ }
            Ok(Err(e)) => {
                eprintln!("  [reader {i}] error: {e:#}");
                errors += 1;
            }
            Err(_) => {
                eprintln!("  [reader {i}] panic");
                errors += 1;
            }
        }
    }

    let elapsed = t0.elapsed();
    let total_mib = total_bytes as f64 / 1_048_576.0;
    let avg_mbps = total_mib / elapsed.as_secs_f64();
    let avg_gbps = avg_mbps * 8.0 / 1000.0;
    eprintln!();
    eprintln!("=== Results (duplex) ===");
    eprintln!("Parallel: {} (errors: {})", parallel, errors);
    eprintln!(
        "Total: {:.0} MiB in {:.3}s",
        total_mib,
        elapsed.as_secs_f64()
    );
    eprintln!("Aggregate: {:.1} MB/s ({:.2} Gbps)", avg_mbps, avg_gbps);
    if parallel > 0 && errors == 0 {
        eprintln!("Per-conn: {:.1} MB/s", avg_mbps / parallel as f64);
    }
    Ok(())
}

// ── QuicTransport mode: same as duplex but through QuicTransport wrapper ──
//
// This matches the prsync benchmark exactly:
//   - Writer: Write trait via QuicTransport (buffered write + flush)
//   - Reader: Read trait via QuicTransport (small reads with internal buffer)
//   - Both threads, same runtime

fn run_quictransport(_parallel: usize) -> Result<()> {
    eprintln!("\n=== s2n-quic: mode=qt connections=1 ===");

    use std::io::{Read, Write};

    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    let rt = Arc::new(tokio::runtime::Runtime::new()?);

    let quic_cfg = QuicConfig {
        mtu: 9000,
        stream_window: 8 * 1024 * 1024,
        conn_window: 32 * 1024 * 1024,
        idle_timeout: Some(std::time::Duration::from_secs(5)),
        flush_threshold: 64 * 1024 * 1024,
    };

    // Inline build_limits (pub(crate), inaccessible from binary)
    let limits = {
        use s2n_quic::provider::limits::Limits;
        let mut l = Limits::new()
            .with_max_open_local_bidirectional_streams(256)?
            .with_max_open_remote_bidirectional_streams(256)?
            .with_bidirectional_remote_data_window(quic_cfg.stream_window)?
            .with_bidirectional_local_data_window(quic_cfg.stream_window)?
            .with_data_window(quic_cfg.conn_window)?;
        if let Some(timeout) = quic_cfg.idle_timeout {
            l = l.with_max_idle_timeout(timeout)?;
        }
        l
    };

    // Create endpoints and connections inside a single block_on.
    // server and client endpoints are MOVED into QuicTransport, not cloned.
    let (mut sender, mut receiver) = rt.block_on(async {
        let mut server = s2n_quic::Server::builder()
            .with_tls((cert_pem.as_str(), key_pem.as_str()))
            .context("server TLS")?
            .with_io("127.0.0.1:0")
            .context("server IO")?
            .with_limits(limits)
            .context("server limits")?
            .start()
            .context("server start")?;

        let server_addr = server.local_addr()?;
        eprintln!("  [server] listening on {server_addr}");

        let client = s2n_quic::Client::builder()
            .with_tls(cert_pem.as_str())
            .context("client TLS")?
            .with_io("0.0.0.0:0")
            .context("client IO")?
            .with_limits(limits)
            .context("client limits")?
            .start()
            .context("client start")?;

        let connect = s2n_quic::client::Connect::new(server_addr).with_server_name("prsync");
        let client_connecting = client.connect(connect);

        let (mut server_conn, mut client_conn) = tokio::try_join!(
            async { server.accept().await.context("server accept") },
            async { client_connecting.await.context("client connect") },
        )?;

        let server_handle = server_conn.handle();
        let client_handle = client_conn.handle();
        let peer = server_conn.remote_addr()?.to_string();

        let client_stream = client_conn.open_bidirectional_stream().await?;
        let (client_recv, mut client_send) = client_stream.split();
        client_send.write_all(&[0u8]).await.ok();

        let server_stream = server_conn
            .accept_bidirectional_stream()
            .await?
            .context("server stream")?;
        let (mut server_recv, server_send) = server_stream.split();
        let mut signal = [0u8; 1];
        let _ = server_recv.read_exact(&mut signal).await;

        // Move endpoints into transports (no Clone needed — p=1)
        let sender = QuicTransport::from_parts(
            QuicEndpoint::Client(client),
            client_handle,
            client_send,
            client_recv,
            format!("127.0.0.1:{}", server_addr.port()),
            quic_cfg.flush_threshold,
            Some(rt.clone()),
        );

        let receiver = QuicTransport::from_parts(
            QuicEndpoint::Server(server),
            server_handle,
            server_send,
            server_recv,
            peer,
            quic_cfg.flush_threshold,
            Some(rt.clone()),
        );

        eprintln!("  [setup] 1 connection ready");
        Ok::<_, anyhow::Error>((sender, receiver))
    })?;

    let t0 = Instant::now();

    // Writer thread: write_all + flush + close (which calls finish)
    let w_handle = std::thread::spawn(move || -> Result<u64> {
        let data = vec![0xABu8; DATA_SIZE as usize];
        let t0 = Instant::now();
        sender.write_all(&data)?;
        sender.flush()?;
        // close() calls flush_writes + finish() — signals EOF to reader
        sender.close()?;
        let elapsed = t0.elapsed();
        let mbps = DATA_SIZE as f64 / elapsed.as_secs_f64() / 1_048_576.0;
        eprintln!(
            "  [writer] {:.1} MB/s [{:.3}s]",
            mbps,
            elapsed.as_secs_f64()
        );
        Ok(DATA_SIZE)
    });

    // Reader thread: read in chunks until EOF
    let r_handle = std::thread::spawn(move || -> Result<u64> {
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let n = receiver.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
        }
        let mbps = total as f64 / t0.elapsed().as_secs_f64() / 1_048_576.0;
        eprintln!("  [reader] {:.1} MB/s", mbps);
        receiver.close()?;
        Ok(total)
    });

    let total_bytes = match w_handle.join() {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            eprintln!("  [writer] error: {e:#}");
            0
        }
        Err(_) => {
            eprintln!("  [writer] panic");
            0
        }
    };
    match r_handle.join() {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => eprintln!("  [reader] error: {e:#}"),
        Err(_) => eprintln!("  [reader] panic"),
    }

    let elapsed = t0.elapsed();
    let total_mib = total_bytes as f64 / 1_048_576.0;
    let avg_mbps = total_mib / elapsed.as_secs_f64();
    let avg_gbps = avg_mbps * 8.0 / 1000.0;
    eprintln!();
    eprintln!("=== Results (qt) ===");
    eprintln!(
        "Total: {:.0} MiB in {:.3}s",
        total_mib,
        elapsed.as_secs_f64()
    );
    eprintln!("Aggregate: {:.1} MB/s ({:.2} Gbps)", avg_mbps, avg_gbps);
    Ok(())
}

// ── Dedicated mode: each connection on its OWN runtime pair ──
//
// Eliminates I/O worker contention entirely: each connection creates
// its own server endpoint (on its own rt) and client endpoint (on its
// own rt).  No two connections share any tokio worker thread.

fn run_dedicated(parallel: usize) -> Result<()> {
    eprintln!(
        "\n=== s2n-quic: mode=dedicated connections={} ===",
        parallel
    );

    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    // Each worker thread owns its pair of (server_rt, client_rt) and
    // handles the entire lifecycle: start server, start client, handshake,
    // send data, measure.
    let t0 = Instant::now();
    let mut handles = Vec::with_capacity(parallel);

    for i in 0..parallel {
        let cp = cert_pem.clone();
        let kp = key_pem.clone();

        handles.push(std::thread::spawn(move || -> Result<u64> {
            // Dedicated server runtime — 1 worker (minimum for background tasks)
            let server_rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()?;
            let server_addr = server_rt.block_on(async {
                let mut server = s2n_quic::Server::builder()
                    .with_tls((cp.as_str(), kp.as_str()))
                    .context("server TLS")?
                    .with_io("127.0.0.1:0")
                    .context("server IO")?
                    .start()
                    .context("server start")?;
                let addr = server.local_addr()?;

                // Accept one connection and drain it
                tokio::spawn(async move {
                    if let Some(conn) = server.accept().await {
                        let _ = server_drain(conn).await;
                    }
                });

                Ok::<_, anyhow::Error>(addr)
            })?;

            // Dedicated client runtime — 1 worker
            let client_rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()?;
            client_rt.block_on(async {
                let client = s2n_quic::Client::builder()
                    .with_tls(cp.as_str())
                    .context("client TLS")?
                    .with_io("0.0.0.0:0")
                    .context("client IO")?
                    .start()
                    .context("client start")?;

                let connect =
                    s2n_quic::client::Connect::new(server_addr).with_server_name("prsync");
                let mut connection = client.connect(connect).await.context("connect")?;

                let mut stream = connection
                    .open_bidirectional_stream()
                    .await
                    .context("open stream")?;

                let data = vec![0xABu8; DATA_SIZE as usize];
                let t_write = Instant::now();
                stream.write_all(&data).await?;
                stream.finish()?;
                let elapsed = t_write.elapsed();

                let mbps = DATA_SIZE as f64 / elapsed.as_secs_f64() / 1_048_576.0;
                eprintln!(
                    "  [conn {i}] {:.1} MB/s ({:.2} Gbps) [{:.3}s]",
                    mbps,
                    mbps * 8.0 / 1000.0,
                    elapsed.as_secs_f64()
                );

                Ok::<u64, anyhow::Error>(DATA_SIZE)
            })
        }));
    }

    let mut total_bytes = 0u64;
    let mut errors = 0usize;
    for (i, h) in handles.into_iter().enumerate() {
        match h.join() {
            Ok(Ok(b)) => total_bytes += b,
            Ok(Err(e)) => {
                eprintln!("  [conn {i}] error: {e:#}");
                errors += 1;
            }
            Err(_) => {
                eprintln!("  [conn {i}] panic");
                errors += 1;
            }
        }
    }

    let elapsed = t0.elapsed();
    let total_mib = total_bytes as f64 / 1_048_576.0;
    let avg_mbps = total_mib / elapsed.as_secs_f64();
    let avg_gbps = avg_mbps * 8.0 / 1000.0;
    eprintln!();
    eprintln!("=== Results (dedicated) ===");
    eprintln!("Parallel: {} (errors: {})", parallel, errors);
    eprintln!(
        "Total: {:.0} MiB in {:.3}s",
        total_mib,
        elapsed.as_secs_f64()
    );
    eprintln!("Aggregate: {:.1} MB/s ({:.2} Gbps)", avg_mbps, avg_gbps);
    if parallel > 0 && errors == 0 {
        eprintln!("Per-conn: {:.1} MB/s", avg_mbps / parallel as f64);
    }
    Ok(())
}

// ── Runner ──────────────────────────────────────────────────────

fn run_concurrent(mode: Mode, parallel: usize) -> Result<()> {
    eprintln!(
        "\n=== s2n-quic: mode={} connections={} ===",
        mode.label(),
        parallel
    );

    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    // For SharedRt mode: server and client share ONE runtime.
    // This matches prsync's architecture where both sides use quic_runtime().
    let shared_rt = if mode == Mode::SharedRt {
        Some(Arc::new(tokio::runtime::Runtime::new()?))
    } else {
        None
    };

    // Server runtime (separate, unless shared-rt mode)
    let server_rt: Arc<tokio::runtime::Runtime> = match &shared_rt {
        Some(rt) => rt.clone(),
        None => Arc::new(tokio::runtime::Runtime::new()?),
    };

    let server_addr = {
        let cp = cert_pem.clone();
        let kp = key_pem.clone();
        let rt = server_rt.clone();
        rt.block_on(async {
            let mut server = s2n_quic::Server::builder()
                .with_tls((cp.as_str(), kp.as_str()))
                .context("server TLS")?
                .with_io("127.0.0.1:0")
                .context("server IO")?
                .start()
                .context("server start")?;
            let addr = server.local_addr()?;
            eprintln!("  [server] listening on {addr}");
            tokio::spawn(async move {
                while let Some(conn) = server.accept().await {
                    tokio::spawn(async move {
                        let _ = server_drain(conn).await;
                    });
                }
            });
            Ok::<SocketAddr, anyhow::Error>(addr)
        })?
    };

    std::thread::sleep(std::time::Duration::from_millis(500));

    // Client runtime: either separate or shared
    let client_rt = match &shared_rt {
        Some(rt) => rt.clone(),
        None => Arc::new(tokio::runtime::Runtime::new()?),
    };

    let t0 = Instant::now();
    let mut handles = Vec::new();

    for _ in 0..parallel {
        let cp = cert_pem.clone();
        let addr = server_addr;
        let rt = client_rt.clone();

        match mode {
            Mode::Raw | Mode::Chunked | Mode::SharedRt => {
                handles.push(std::thread::spawn(move || {
                    rt.block_on(async {
                        let client = s2n_quic::Client::builder()
                            .with_tls(cp.as_str())
                            .context("client TLS")?
                            .with_io("0.0.0.0:0")
                            .context("client IO")?
                            .start()
                            .context("client start")?;

                        let connect =
                            s2n_quic::client::Connect::new(addr).with_server_name("prsync");
                        let mut connection = client.connect(connect).await.context("connect")?;

                        match mode {
                            Mode::Raw | Mode::SharedRt => client_raw(&mut connection).await,
                            Mode::Chunked => client_chunked(&mut connection).await,
                            Mode::BlockOnChunked | Mode::Duplex | Mode::Qt | Mode::Dedicated => {
                                unreachable!()
                            }
                        }
                    })
                }));
            }
            Mode::BlockOnChunked => {
                handles.push(std::thread::spawn(move || client_blockon_thread(cp, addr)));
            }
            Mode::Duplex | Mode::Qt | Mode::Dedicated => {
                // handled in main()
                unreachable!()
            }
        }
    }

    let mut total_bytes = 0u64;
    let mut errors = 0usize;
    for (i, h) in handles.into_iter().enumerate() {
        match h.join() {
            Ok(Ok(bytes)) => total_bytes += bytes,
            Ok(Err(e)) => {
                eprintln!("  [client {i}] error: {e:#}");
                errors += 1;
            }
            Err(_) => {
                eprintln!("  [client {i}] panic");
                errors += 1;
            }
        }
    }

    let elapsed = t0.elapsed();
    let total_mib = total_bytes as f64 / 1_048_576.0;
    let avg_mbps = total_mib / elapsed.as_secs_f64();
    let avg_gbps = avg_mbps * 8.0 / 1000.0;
    eprintln!();
    eprintln!("=== Results (mode={}) ===", mode.label());
    eprintln!("Parallel: {} (errors: {})", parallel, errors);
    eprintln!(
        "Total: {:.0} MiB in {:.3}s",
        total_mib,
        elapsed.as_secs_f64()
    );
    eprintln!("Aggregate: {:.1} MB/s ({:.2} Gbps)", avg_mbps, avg_gbps);
    if parallel > 0 && errors == 0 {
        eprintln!("Per-conn: {:.1} MB/s", avg_mbps / parallel as f64);
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let parallel: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
    let mode = args.get(2).map(|s| Mode::from_str(s)).unwrap_or(Mode::Raw);

    match mode {
        Mode::Duplex => return run_duplex(parallel),
        Mode::Qt => return run_quictransport(parallel),
        Mode::Dedicated => return run_dedicated(parallel),
        _ => {}
    }
    run_concurrent(mode, parallel)
}
