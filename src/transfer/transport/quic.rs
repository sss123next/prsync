//! QUIC transport — encrypted UDP with built-in multiplexing.
//!
//! Uses **s2n-quic** (AWS) with the rustls TLS provider.  A **global
//! multi-threaded tokio runtime** drives all endpoints, so stream data
//! is flushed reliably.
//!
//! # Architecture
//!
//! [`QuicConfig`] controls MTU, flow-control windows, and idle timeout.
//! Presets (`fast` / `gigabit` / `internet`) are set via CLI args.
//!
//! # Stream initiation protocol
//!
//! QUIC only sends STREAM frames when there is data to write; merely
//! calling `open_bidirectional_stream()` does not notify the remote
//! peer.  We therefore use an internal 1-byte signal:
//!
//! 1. `connect()` opens a stream and sends the signal byte `0x00`.
//! 2. `accept_quic()` accepts the stream and reads the signal byte.
//! 3. Normal bidirectional data flow proceeds thereafter.
//!
//! # Drop order
//!
//! `runtime` is declared **last** so the endpoint is dropped first
//! (stopping I/O tasks), then the runtime shuts down.

use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use s2n_quic::connection::Handle;
use s2n_quic::provider::limits::Limits;
use s2n_quic::provider::tls::rustls as tls_rustls;
use s2n_quic::stream::{ReceiveStream, SendStream};
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

use super::Transport;

/// Default QUIC port.
const QUIC_DEFAULT_PORT: u16 = 8731;

/// Size of the internal read buffer — batches small `read_exact` calls
/// (e.g. 4-byte length prefixes) into a single `block_on` fill.
const READ_BATCH: usize = 256 * 1024; // 256 KiB

/// Global tokio multi-thread runtime shared by all QUIC operations.
pub(crate) fn quic_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Runtime::new().expect("failed to create global QUIC tokio runtime")
    })
}

// ── QUIC tuning configuration ───────────────────────────────────

/// QUIC performance tuning parameters.
///
/// Controls MTU, flow-control windows, idle timeout, and write-buffer
/// flushing behaviour.  Create from [`crate::cli::args::Args`] via
/// [`QuicConfig::from_args`] or build manually for a preset.
#[derive(Debug, Clone, Copy)]
pub struct QuicConfig {
    /// Initial MTU (bytes).  65535 = jumbo frames on loopback/fast LAN;
    /// 1200–1500 for internet.
    pub mtu: u16,
    /// Per-stream receive window (bytes).  Larger ⇒ more data in-flight
    /// before needing ACKs.  BDP = bandwidth × RTT.
    pub stream_window: u64,
    /// Connection-level receive window (bytes).
    pub conn_window: u64,
    /// Connection idle timeout.  No timeout if `None`.
    pub idle_timeout: Option<Duration>,
    /// Write-buffer flush threshold.  Accumulate this many bytes before
    /// flushing to the send stream (each flush = one `block_on`).
    /// Set to `usize::MAX` to defer all flushing to explicit `.flush()`.
    pub flush_threshold: usize,
}

impl Default for QuicConfig {
    fn default() -> Self {
        Self {
            mtu: 1200,
            stream_window: 256 * 1024, // 256 KiB
            conn_window: 1024 * 1024,  // 1 MiB
            idle_timeout: None,
            flush_threshold: 65536, // 64 KiB — balance latency vs block_on overhead
        }
    }
}

impl QuicConfig {
    /// Build from CLI args.
    pub fn from_args(args: &crate::cli::args::Args) -> Self {
        let idle_timeout = {
            let t = args.quic_idle_timeout();
            if t.as_secs() == 0 {
                None
            } else {
                Some(t)
            }
        };
        let flush_threshold = args.quic_mtu() as usize * 8; // ~MTU × 8
        Self {
            mtu: args.quic_mtu(),
            stream_window: args.quic_stream_window(),
            conn_window: args.quic_conn_window(),
            idle_timeout,
            flush_threshold,
        }
    }

    /// Fast / loopback / 10GbE+ preset.
    ///
    /// Uses 9000 MTU (standard jumbo frame, safe everywhere),
    /// 8 MiB stream / 32 MiB connection windows, 15s idle timeout,
    /// 256 KiB flush threshold (bigger batches for jumbo frames).
    pub fn fast() -> Self {
        Self {
            mtu: 9000,
            stream_window: 8 * 1024 * 1024,
            conn_window: 32 * 1024 * 1024,
            idle_timeout: Some(Duration::from_secs(15)),
            flush_threshold: 256 * 1024,
        }
    }

    /// Gigabit LAN preset.
    pub fn gigabit() -> Self {
        Self {
            mtu: 9000,
            stream_window: 2 * 1024 * 1024,
            conn_window: 8 * 1024 * 1024,
            idle_timeout: Some(Duration::from_secs(30)),
            flush_threshold: 256 * 1024,
        }
    }

    /// Internet / WAN preset.
    pub fn internet() -> Self {
        Self {
            mtu: 1200,
            stream_window: 512 * 1024,
            conn_window: 2 * 1024 * 1024,
            idle_timeout: Some(Duration::from_secs(120)),
            flush_threshold: 65536,
        }
    }
}

/// Build s2n-quic [`Limits`] from a [`QuicConfig`].
///
/// These are applied to the endpoint builder via `.with_limits()`.
pub(crate) fn build_limits(cfg: &QuicConfig) -> Result<Limits> {
    let mut limits = Limits::new()
        .with_max_open_local_bidirectional_streams(256)?
        .with_max_open_remote_bidirectional_streams(256)?
        .with_bidirectional_remote_data_window(cfg.stream_window)?
        .with_bidirectional_local_data_window(cfg.stream_window)?
        .with_data_window(cfg.conn_window)?;

    if let Some(timeout) = cfg.idle_timeout {
        limits = limits.with_max_idle_timeout(timeout)?;
    }

    Ok(limits)
}

/// ── Endpoint holder ────────────────────────────────────────────
///
/// s2n-quic's `Client` and `Server` are different types.  We store
/// whichever was used to create this transport so it lives as long as
/// the connection.
pub enum QuicEndpoint {
    /// A QUIC client endpoint.
    Client(s2n_quic::Client),
    /// A QUIC server endpoint.
    Server(s2n_quic::Server),
}

/// QUIC transport wrapping an s2n-quic connection and split stream.
///
/// **Performance note:** Writes are buffered internally to reduce
/// expensive `block_on` calls into the tokio runtime.  The buffer is
/// flushed on [`Write::flush`] or when it exceeds the flush threshold.
///
/// **Read buffering:** A 256 KiB read buffer batches small reads so
/// that tiny `read_exact` calls (4-byte length prefixes) are served
/// without an extra `block_on` into the tokio runtime.
pub struct QuicTransport {
    /// The QUIC endpoint (must outlive connection/streams).
    _endpoint: QuicEndpoint,
    /// The QUIC connection handle (for `close()` etc.).
    connection_handle: Handle,
    /// Bidirectional send stream.
    send: SendStream,
    /// Bidirectional receive stream.
    recv: ReceiveStream,
    /// Peer address for identification.
    peer: String,
    /// Write buffer — accumulates data and flushes in batches.
    write_buf: Vec<u8>,
    /// Flush threshold: when `write_buf` exceeds this, auto-flush.
    flush_threshold: usize,
    /// Read buffer — batches small reads to reduce `block_on` calls.
    read_buf: Vec<u8>,
    /// Current position in `read_buf`.
    read_pos: usize,
    /// Dedicated tokio runtime for this connection (optional).
    /// When `Some`, all `block_on` calls use this runtime instead of
    /// the global one, isolating I/O for multi-connection scenarios.
    runtime: Option<Arc<tokio::runtime::Runtime>>,
    // ── Profiling counters ─────────────────────────────────────
    prof_write_us: u64,
    prof_write_calls: u64,
    prof_write_bytes: u64,
    prof_read_us: u64,
    prof_read_calls: u64,
    prof_read_bytes: u64,
}

impl QuicTransport {
    /// Connect to a QUIC server.
    ///
    /// `cfg` controls MTU, flow-control windows, and idle timeout.
    pub fn connect(
        host: &str,
        port: u16,
        expected_fingerprint: Option<&[u8]>,
        cfg: &QuicConfig,
    ) -> Result<Self> {
        let port = if port == 0 { QUIC_DEFAULT_PORT } else { port };
        let addr = format!("{host}:{port}");
        let server_addr: SocketAddr = addr
            .to_socket_addrs()?
            .next()
            .with_context(|| format!("could not resolve {addr}"))?;

        // ── Dedicated per-connection tokio runtime ──────────────
        //
        // Each QUIC transport gets its OWN single-worker runtime.
        // This eliminates I/O worker contention when multiple
        // connections run in parallel (the key insight from the
        // dedicated-mode benchmark: 5 connections × 1 worker each
        // saturates 16 physical cores at 11.63 Gbps).
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .context("failed to build dedicated QUIC runtime")?;
        let hostname = host.to_string();

        // ── Build custom rustls client config ──────────────────
        //
        // TOFU (trust on first use) or fingerprint verification.
        let tls_client_config: Arc<rustls::ClientConfig> = if let Some(fp) = expected_fingerprint {
            Arc::new(
                rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(
                        crate::transfer::transport::tls::FingerprintVerifier {
                            expected: fp.to_vec(),
                        },
                    ))
                    .with_no_client_auth(),
            )
        } else {
            Arc::new(
                rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(
                        crate::transfer::transport::tls::TofuVerifier,
                    ))
                    .with_no_client_auth(),
            )
        };

        // Wrap in s2n-quic rustls provider
        #[allow(deprecated)]
        let tls = tls_rustls::Client::from(tls_client_config);

        let limits = build_limits(cfg)?;

        let (client, connection, send, recv) = rt.block_on(async {
            let client = s2n_quic::Client::builder()
                .with_tls(tls)
                .context("failed to build s2n-quic client TLS")?
                .with_io("0.0.0.0:0")
                .context("failed to build s2n-quic client IO")?
                .with_limits(limits)
                .context("failed to set s2n-quic client limits")?
                .start()
                .context("failed to start s2n-quic client")?;

            let connect =
                s2n_quic::client::Connect::new(server_addr).with_server_name(hostname.as_str());
            let mut connection = client
                .connect(connect)
                .await
                .context("s2n-quic connection failed")?;

            let stream = connection
                .open_bidirectional_stream()
                .await
                .context("failed to open bidirectional stream")?;

            let (recv_stream, mut send_stream) = stream.split();

            // Send stream-open signal byte
            send_stream
                .write_all(&[0u8])
                .await
                .context("failed to write stream-open signal")?;

            Ok::<_, anyhow::Error>((client, connection, send_stream, recv_stream))
        })?;

        let handle = connection.handle();
        let peer = format!("{host}:{port}");

        Ok(Self {
            _endpoint: QuicEndpoint::Client(client),
            connection_handle: handle,
            send,
            recv,
            peer,
            write_buf: Vec::with_capacity(8192),
            flush_threshold: cfg.flush_threshold,
            read_buf: Vec::with_capacity(READ_BATCH),
            read_pos: 0,
            runtime: Some(Arc::new(rt)),
            prof_write_us: 0,
            prof_write_calls: 0,
            prof_write_bytes: 0,
            prof_read_us: 0,
            prof_read_calls: 0,
            prof_read_bytes: 0,
        })
    }
}

impl Read for QuicTransport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // 1. Serve from internal buffer first — avoids a block_on for
        //    small reads (e.g. 4-byte length prefixes).
        if self.read_pos < self.read_buf.len() {
            let avail = self.read_buf.len() - self.read_pos;
            let n = buf.len().min(avail);
            buf[..n].copy_from_slice(&self.read_buf[self.read_pos..self.read_pos + n]);
            self.read_pos += n;
            return Ok(n);
        }

        // 2. Buffer empty. For large requests read directly from
        //    s2n-quic to avoid an extra copy through our buffer.
        if buf.len() >= READ_BATCH {
            let t0 = Instant::now();
            let rt: &tokio::runtime::Runtime = self.runtime.as_deref().unwrap_or(quic_runtime());
            let result = rt
                .block_on(self.recv.read(buf))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))?;
            let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
            self.prof_read_us += us as u64;
            self.prof_read_calls += 1;
            self.prof_read_bytes += result as u64;
            return Ok(result);
        }

        // 3. Small request: fill buffer from s2n-quic, serve from it.
        let t0 = Instant::now();
        let n = {
            let mut tmp = vec![0u8; READ_BATCH];
            let rt: &tokio::runtime::Runtime = self.runtime.as_deref().unwrap_or(quic_runtime());
            let n = rt
                .block_on(self.recv.read(&mut tmp))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))?;
            if n == 0 {
                return Ok(0); // EOF
            }
            tmp.truncate(n);
            self.read_buf = tmp;
            self.read_pos = 0;
            n
        };
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        self.prof_read_us += us as u64;
        self.prof_read_calls += 1;
        self.prof_read_bytes += n as u64;

        let avail = self.read_buf.len();
        let n2 = buf.len().min(avail);
        buf[..n2].copy_from_slice(&self.read_buf[..n2]);
        self.read_pos = n2;
        Ok(n2)
    }
}

impl Write for QuicTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // Accumulate into the write buffer.  Auto-flush when threshold
        // is exceeded so that a single `block_on` sends a large chunk.
        self.write_buf.extend_from_slice(buf);
        if self.write_buf.len() >= self.flush_threshold {
            self.flush_writes()?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_writes()
    }
}

impl QuicTransport {
    /// Internal: flush the write buffer to the send stream.
    fn flush_writes(&mut self) -> std::io::Result<()> {
        if self.write_buf.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.write_buf);
        let t0 = Instant::now();
        let rt: &tokio::runtime::Runtime = self.runtime.as_deref().unwrap_or(quic_runtime());
        let result = rt
            .block_on(self.send.write_all(&data))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e));
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        self.prof_write_us += us as u64;
        self.prof_write_calls += 1;
        self.prof_write_bytes += data.len() as u64;
        result
    }

    /// Return the connection handle for diagnostics.
    pub fn handle(&self) -> &Handle {
        &self.connection_handle
    }

    /// Construct a `QuicTransport` from pre-existing parts.
    ///
    /// Used when accepting multiple connections from a shared endpoint
    /// or constructing paired connections for benchmarking.
    pub fn from_parts(
        endpoint: QuicEndpoint,
        connection_handle: Handle,
        send: SendStream,
        recv: ReceiveStream,
        peer: String,
        flush_threshold: usize,
        runtime: Option<Arc<tokio::runtime::Runtime>>,
    ) -> Self {
        Self {
            _endpoint: endpoint,
            connection_handle,
            send,
            recv,
            peer,
            write_buf: Vec::with_capacity(8192),
            flush_threshold,
            read_buf: Vec::with_capacity(READ_BATCH),
            read_pos: 0,
            runtime,
            prof_write_us: 0,
            prof_write_calls: 0,
            prof_write_bytes: 0,
            prof_read_us: 0,
            prof_read_calls: 0,
            prof_read_bytes: 0,
        }
    }

    fn do_close(&mut self) -> Result<()> {
        // Flush any remaining buffered data, then finish the stream.
        self.flush_writes()
            .map_err(|e| anyhow::anyhow!("QUIC flush before close: {e}"))?;

        // Finish the send stream so the peer sees EOF.
        self.send
            .finish()
            .map_err(|e| anyhow::anyhow!("QUIC finish: {e}"))?;

        // Brief yield so the I/O worker transmits the FIN frame.
        {
            let rt: &tokio::runtime::Runtime = self.runtime.as_deref().unwrap_or(quic_runtime());
            rt.block_on(async {
                tokio::time::sleep(Duration::from_millis(1)).await;
            });
        }

        // ── Profiling report ────────────────────────────────────
        let w_us = self.prof_write_us;
        let w_calls = self.prof_write_calls;
        let w_bytes = self.prof_write_bytes;
        let r_us = self.prof_read_us;
        let r_calls = self.prof_read_calls;
        let r_bytes = self.prof_read_bytes;
        if w_calls > 0 || r_calls > 0 {
            eprintln!(
                "  QUIC profile: write {} calls / {:.1} MiB / {:.1}ms avg {:.1}μs/call; \
                 read {} calls / {:.1} MiB / {:.1}ms avg {:.1}μs/call",
                w_calls,
                w_bytes as f64 / 1_048_576.0,
                w_us as f64 / 1000.0,
                w_us as f64 / w_calls.max(1) as f64,
                r_calls,
                r_bytes as f64 / 1_048_576.0,
                r_us as f64 / 1000.0,
                r_us as f64 / r_calls.max(1) as f64,
            );
        }

        Ok(())
    }
}

impl Transport for QuicTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        self.do_close()
    }
}

// ── Server-side ─────────────────────────────────────────────────

/// Accept an incoming QUIC connection.
///
/// `cfg` controls MTU, flow-control windows, and idle timeout.
pub fn accept_quic(
    host: &str,
    port: u16,
    cert_pem: &[u8],
    key_pem: &[u8],
    cfg: &QuicConfig,
) -> Result<QuicTransport> {
    use pem::parse;

    let port = if port == 0 { QUIC_DEFAULT_PORT } else { port };
    let addr = format!("{host}:{port}");
    let listen_addr: SocketAddr = addr
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("could not resolve {addr}"))?;

    // ── Dedicated per-connection tokio runtime ──────────────────
    //
    // Each accepted QUIC transport gets its own single-worker
    // runtime, mirroring the client side and the dedicated-mode
    // benchmark architecture.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .context("failed to build dedicated QUIC runtime")?;
    let cert_str = std::str::from_utf8(cert_pem)?;
    let key_str = std::str::from_utf8(key_pem)?;

    // Parse PEM to validate early (s2n-quic's with_tls accepts PEM strings)
    let _cert_parsed =
        parse(cert_str).map_err(|e| anyhow::anyhow!("failed to parse cert PEM: {e}"))?;
    let _key_parsed =
        parse(key_str).map_err(|e| anyhow::anyhow!("failed to parse key PEM: {e}"))?;

    let limits = build_limits(cfg)?;

    let (server, connection, send, recv, peer) = rt.block_on(async {
        let mut server = s2n_quic::Server::builder()
            .with_tls((cert_str, key_str))
            .context("failed to build s2n-quic server TLS")?
            .with_io(listen_addr)
            .context("failed to build s2n-quic server IO")?
            .with_limits(limits)
            .context("failed to set s2n-quic server limits")?
            .start()
            .context("failed to start s2n-quic server")?;

        // Accept connection (5s timeout)
        let mut connection = tokio::time::timeout(Duration::from_secs(5), server.accept())
            .await
            .context("QUIC server accept timed out")?
            .context("QUIC server endpoint closed unexpectedly")?;

        let peer = connection.remote_addr()?.to_string();

        // Accept the bidirectional stream (with signal byte)
        let stream = tokio::time::timeout(
            Duration::from_secs(5),
            connection.accept_bidirectional_stream(),
        )
        .await
        .context("accept_bidirectional_stream timed out")?
        .context("failed to accept bidirectional stream (peer {peer})")?
        .context("connection closed before stream was accepted")?;

        let (mut recv_stream, send_stream) = stream.split();

        // Read the client's 1-byte stream-open signal
        let mut signal = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(5), recv_stream.read_exact(&mut signal))
            .await
            .context("stream-open signal timed out")?
            .map_err(|e| anyhow::anyhow!("stream-open signal error: {e}"))?;

        let handle = connection.handle();

        Ok::<_, anyhow::Error>((server, handle, send_stream, recv_stream, peer))
    })?;

    Ok(QuicTransport {
        _endpoint: QuicEndpoint::Server(server),
        connection_handle: connection,
        send,
        recv,
        peer,
        write_buf: Vec::with_capacity(8192),
        flush_threshold: cfg.flush_threshold,
        read_buf: Vec::with_capacity(READ_BATCH),
        read_pos: 0,
        runtime: Some(Arc::new(rt)),
        prof_write_us: 0,
        prof_write_calls: 0,
        prof_write_bytes: 0,
        prof_read_us: 0,
        prof_read_calls: 0,
        prof_read_bytes: 0,
    })
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;

    #[test]
    fn test_quic_transport_is_send() {
        fn check_send<T: Send>() {}
        check_send::<QuicTransport>();
    }

    /// Integration test: QUIC loopback. Server and client share the
    /// global multi-thread tokio runtime.
    #[test]
    fn test_quic_loopback_connect() {
        let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
        let cert_pem = cert.cert.pem().into_bytes();
        let key_pem = cert.key_pair.serialize_pem().into_bytes();
        let cert_str = std::str::from_utf8(&cert_pem).unwrap().to_string();

        let port: u16 = 18731;
        let cfg = QuicConfig::fast();

        let server = std::thread::spawn(move || {
            match accept_quic("127.0.0.1", port, &cert_pem, &key_pem, &cfg) {
                Ok(mut t) => {
                    let _ = t.write_all(b"Hello QUIC!");
                    t.close().ok();
                }
                Err(e) => panic!("accept_quic: {e:?}"),
            }
        });

        // Give server time to start listening
        std::thread::sleep(Duration::from_millis(500));

        // Connect client using PEM cert as trusted CA (echo-style)
        let rt = quic_runtime();
        let mut client = rt.block_on(async {
            use tokio::io::AsyncWriteExt;

            let client = s2n_quic::Client::builder()
                .with_tls(cert_str.as_str())
                .expect("client TLS")
                .with_io("0.0.0.0:0")
                .expect("client IO")
                .with_limits(build_limits(&cfg).expect("limits"))
                .expect("client limits")
                .start()
                .expect("client start");

            let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            let connect = s2n_quic::client::Connect::new(addr).with_server_name("prsync");
            let mut connection = client.connect(connect).await.expect("s2n-quic connect");

            let stream = connection
                .open_bidirectional_stream()
                .await
                .expect("open stream");
            let (recv, mut send) = stream.split();

            // Signal byte
            send.write_all(&[0u8]).await.ok();

            let handle = connection.handle();
            crate::transfer::transport::quic::QuicTransport::from_parts(
                crate::transfer::transport::quic::QuicEndpoint::Client(client),
                handle,
                send,
                recv,
                format!("127.0.0.1:{port}"),
                cfg.flush_threshold,
                None,
            )
        });

        let mut buf = vec![0u8; 32];
        let n = client.read(&mut buf).expect("QUIC client read");
        buf.truncate(n);
        assert!(n >= 11, "QUIC client read only {} bytes", n);
        assert_eq!(&buf[..11], b"Hello QUIC!");

        client.close().expect("QUIC client close");
        server.join().expect("server thread panicked");
    }

    /// QUIC frame roundtrip: send an encoded Frame over QUIC transport,
    /// server decodes it and replies with Complete.
    #[test]
    fn test_quic_frame_roundtrip() {
        let _ = rustls::crypto::ring::default_provider().install_default();

        let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
        let cert_pem = cert.cert.pem().into_bytes();
        let key_pem = cert.key_pair.serialize_pem().into_bytes();
        let cert_str = std::str::from_utf8(&cert_pem).unwrap().to_string();

        let port: u16 = 18732;
        let cfg = QuicConfig::fast();

        let server = std::thread::spawn(move || {
            match accept_quic("127.0.0.1", port, &cert_pem, &key_pem, &cfg) {
                Ok(mut t) => {
                    // Read a frame
                    use crate::transfer::proto::codec::{decode_frame, encode_frame, read_frame};
                    use crate::transfer::proto::frame::Frame;

                    let buf = read_frame(&mut t).expect("server read frame");
                    let (frame, _) = decode_frame(&buf).expect("server decode frame");
                    assert!(matches!(frame, Frame::Hello { .. }));

                    // Reply with Complete
                    let reply = Frame::Complete { status: 0 };
                    let encoded = encode_frame(&reply).expect("encode complete");
                    t.write_all(&encoded).expect("server write complete");
                    t.flush().expect("server flush");
                    t.close().ok();
                }
                Err(e) => panic!("accept_quic: {e:?}"),
            }
        });

        std::thread::sleep(Duration::from_millis(500));

        let rt = quic_runtime();
        let mut client = rt.block_on(async {
            use tokio::io::AsyncWriteExt;

            let client = s2n_quic::Client::builder()
                .with_tls(cert_str.as_str())
                .expect("client TLS")
                .with_io("0.0.0.0:0")
                .expect("client IO")
                .with_limits(build_limits(&cfg).expect("limits"))
                .expect("client limits")
                .start()
                .expect("client start");

            let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            let connect = s2n_quic::client::Connect::new(addr).with_server_name("prsync");
            let mut connection = client.connect(connect).await.expect("s2n-quic connect");

            let stream = connection
                .open_bidirectional_stream()
                .await
                .expect("open stream");
            let (recv, mut send) = stream.split();

            send.write_all(&[0u8]).await.ok();

            let handle = connection.handle();
            crate::transfer::transport::quic::QuicTransport::from_parts(
                crate::transfer::transport::quic::QuicEndpoint::Client(client),
                handle,
                send,
                recv,
                format!("127.0.0.1:{port}"),
                cfg.flush_threshold,
                None,
            )
        });

        // Send Hello frame
        use crate::transfer::proto::codec::encode_frame;
        use crate::transfer::proto::frame::Frame;
        let hello = Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec!["test".into(), "mothcdc".into()],
        };
        let encoded = encode_frame(&hello).expect("encode hello");
        client.write_all(&encoded).expect("client write hello");
        client.flush().expect("client flush");

        // Read Complete
        let buf =
            crate::transfer::proto::codec::read_frame(&mut client).expect("client read complete");
        let (reply, _) =
            crate::transfer::proto::codec::decode_frame(&buf).expect("client decode complete");
        assert!(matches!(reply, Frame::Complete { status: 0 }));

        client.close().expect("QUIC client close");
        server.join().expect("server thread panicked");
    }
}
