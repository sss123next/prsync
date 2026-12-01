//! QUIC transport — encrypted UDP with built-in multiplexing.
//!
//! Uses `quinn` with a **global multi-threaded tokio runtime** shared by
//! all endpoints/connections. Worker threads drive I/O continuously, so
//! stream data is flushed reliably.
//!
//! # QUIC tuning
//!
//! A [`QuicConfig`] controls MTU, flow-control windows, and idle timeout.
//! Presets (`fast` / `gigabit` / `internet`) or individual overrides
//! are set via CLI args (`--quic-preset`, `--quic-mtu`, …).
//!
//! # Stream initiation protocol
//!
//! QUIC only sends STREAM frames when there is data to write; merely
//! calling `open_bi()` does not notify the remote peer.  We therefore
//! use an internal 1-byte signal:
//!
//! 1. `connect()` calls `open_bi()`, writes the signal byte `0x00`.
//! 2. `accept_quic()` calls `accept_bi()`, reads (and discards) the
//!    signal byte.
//! 3. Normal bidirectional data flow proceeds thereafter.
//!
//! # Drop order
//!
//! `runtime` is declared **last** so the endpoint is dropped first
//! (stopping I/O tasks), then the runtime shuts down.

use std::future::IntoFuture;
use std::io::{Read, Write};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};

use super::Transport;

/// Default QUIC port.
const QUIC_DEFAULT_PORT: u16 = 8731;

/// Global tokio multi-thread runtime shared by all QUIC operations.
pub(crate) fn quic_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Runtime::new()
            .expect("failed to create global QUIC tokio runtime")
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
    /// flushing to the quinn send stream (each flush = one `block_on`).
    /// Set to `usize::MAX` to defer all flushing to explicit `.flush()`.
    pub flush_threshold: usize,
}

impl Default for QuicConfig {
    fn default() -> Self {
        Self {
            mtu: 1200,
            stream_window: 256 * 1024,   // 256 KiB (quinn default)
            conn_window: 1024 * 1024,    // 1 MiB (quinn default)
            idle_timeout: None,
            flush_threshold: 65536,      // 64 KiB — balance latency vs block_on overhead
        }
    }
}

impl QuicConfig {
    /// Build from CLI args.
    pub fn from_args(args: &crate::cli::args::Args) -> Self {
        let idle_timeout = {
            let t = args.quic_idle_timeout();
            if t.as_secs() == 0 { None } else { Some(t) }
        };
        // 64 KiB flush threshold — small enough for pipelining (quinn
        // gets data incrementally while encoding continues), large enough
        // to amortise block_on overhead.  The sender writes per-chunk
        // (~6 MiB), so each chunk triggers exactly one auto-flush.
        // `usize::MAX` would defeat pipelining and *reduce* throughput.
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
            flush_threshold: 256 * 1024, // 256 KiB — jumbo MTU × ~28
        }
    }

    /// Gigabit LAN preset.
    pub fn gigabit() -> Self {
        Self {
            mtu: 9000,
            stream_window: 2 * 1024 * 1024,
            conn_window: 8 * 1024 * 1024,
            idle_timeout: Some(Duration::from_secs(30)),
            flush_threshold: 256 * 1024, // 256 KiB
        }
    }

    /// Internet / WAN preset.
    pub fn internet() -> Self {
        Self {
            mtu: 1200,
            stream_window: 512 * 1024,
            conn_window: 2 * 1024 * 1024,
            idle_timeout: Some(Duration::from_secs(120)),
            flush_threshold: 65536, // 64 KiB — fine-grained for WAN latency
        }
    }
}

/// Build a quinn `TransportConfig` from a `QuicConfig`.
pub(crate) fn build_transport_config(cfg: &QuicConfig) -> quinn::TransportConfig {
    let mut tc = quinn::TransportConfig::default();
    tc.max_concurrent_bidi_streams(quinn::VarInt::from_u32(256));
    tc.stream_receive_window(quinn::VarInt::from_u64(cfg.stream_window).unwrap_or(quinn::VarInt::MAX));
    tc.receive_window(quinn::VarInt::from_u64(cfg.conn_window).unwrap_or(quinn::VarInt::MAX));
    // send_window takes u64 (unlike stream/receive_window which take VarInt)
    tc.send_window(cfg.conn_window);
    tc.initial_mtu(cfg.mtu);
    if let Some(timeout) = cfg.idle_timeout {
        let ms = timeout.as_millis();
        let max_ms = u64::from(quinn::VarInt::MAX);
        let ms = ms.min(max_ms as u128) as u64;
        tc.max_idle_timeout(Some(
            quinn::IdleTimeout::from(quinn::VarInt::from_u64(ms).unwrap_or(quinn::VarInt::MAX)),
        ));
    }
    tc
}

/// Apply socket buffer sizes to a UDP socket for QUIC.
fn tune_udp_socket(socket: &UdpSocket, cfg: &QuicConfig) {
    use std::os::unix::io::AsRawFd;
    let fd = socket.as_raw_fd();
    // Enable address reuse to avoid EADDRINUSE on rapid restart
    let reuse: libc::c_int = 1;
    // SAFETY: fd is valid
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            &reuse as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
    // Pick a sensible buffer: at least MTU * 256 for the BDP
    let buf_size = (cfg.conn_window as libc::c_int)
        .max(cfg.mtu as libc::c_int * 256)
        .min(libc::c_int::MAX);
    // SAFETY: fd is valid
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            &buf_size as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            &buf_size as *const _ as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

/// Size of the internal read buffer — batches small `read_exact` calls
/// (e.g. 4-byte length prefixes) into a single `block_on` fill.
const READ_BATCH: usize = 256 * 1024; // 256 KiB

/// QUIC transport wrapping a quinn connection and bi-directional stream.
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
    endpoint: quinn::Endpoint,
    /// The QUIC connection.
    #[allow(dead_code)]
    connection: quinn::Connection,
    /// Bidirectional send stream.
    send: quinn::SendStream,
    /// Bidirectional receive stream.
    recv: quinn::RecvStream,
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

        let rt = quic_runtime();
        let hostname_str = host.to_string();

        // Build rustls client config
        let tls_config = if let Some(fp) = expected_fingerprint {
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

        let quic_client_config = QuicClientConfig::try_from(tls_config)
            .map_err(|e| anyhow::anyhow!("failed to create QUIC client config: {e}"))?;

        let mut client_config = quinn::ClientConfig::new(Arc::new(quic_client_config));
        let transport_config = build_transport_config(cfg);
        client_config.transport_config(Arc::new(transport_config));

        let local_addr: SocketAddr = if server_addr.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };

        // Everything inside block_on so tokio::spawn (used by quinn
        // internally) has a valid runtime context.
        let (endpoint, connection, send, recv) = rt.block_on(async {
            let socket = UdpSocket::bind(local_addr)
                .context("failed to bind UDP socket")?;
            tune_udp_socket(&socket, cfg);

            let mut endpoint = quinn::Endpoint::new(
                quinn::EndpointConfig::default(),
                None,
                socket,
                Arc::new(quinn::TokioRuntime),
            )
            .context("failed to create QUIC endpoint")?;

            endpoint.set_default_client_config(client_config);

            let connecting = endpoint
                .connect(server_addr, &hostname_str)
                .context("failed to initiate QUIC connection")?;

            let connection = connecting
                .await
                .context("QUIC connection failed")?;

            let (mut send, recv) = connection
                .open_bi()
                .await
                .context("failed to open bidirectional QUIC stream")?;

            // Send the stream-open signal. QUIC only sends STREAM
            // frames when data is written — open_bi() alone does
            // not notify the remote side.
            send.write(&[0u8])
                .await
                .context("failed to write stream-open signal")?;

            Ok::<_, anyhow::Error>((endpoint, connection, send, recv))
        })?;

        let peer = format!("{host}:{port}");

        Ok(Self {
            endpoint,
            connection,
            send,
            recv,
            peer,
            write_buf: Vec::with_capacity(8192), // small initial cap; flush_threshold controls auto-flush
            flush_threshold: cfg.flush_threshold,
            read_buf: Vec::with_capacity(READ_BATCH),
            read_pos: 0,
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

        // 2. Buffer empty. For large requests read directly from quinn
        //    to avoid an extra copy through our buffer.
        if buf.len() >= READ_BATCH {
            let t0 = Instant::now();
            let result = match quic_runtime()
                .block_on(self.recv.read(buf))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))?
            {
                Some(n) => n as usize,
                None => 0,
            };
            let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
            self.prof_read_us += us as u64;
            self.prof_read_calls += 1;
            self.prof_read_bytes += result as u64;
            return Ok(result);
        }

        // 3. Small request: fill buffer from quinn, serve from it.
        let t0 = Instant::now();
        let n = {
            let mut tmp = vec![0u8; READ_BATCH];
            match quic_runtime()
                .block_on(self.recv.read(&mut tmp))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e))?
            {
                Some(n) => {
                    tmp.truncate(n);
                    self.read_buf = tmp;
                    self.read_pos = 0;
                    n
                }
                None => return Ok(0),
            }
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
    /// Internal: flush the write buffer to the quinn send stream.
    fn flush_writes(&mut self) -> std::io::Result<()> {
        if self.write_buf.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.write_buf);
        let t0 = Instant::now();
        let result = quic_runtime()
            .block_on(self.send.write_all(&data))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::ConnectionReset, e));
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        self.prof_write_us += us as u64;
        self.prof_write_calls += 1;
        self.prof_write_bytes += data.len() as u64;
        result
    }

    /// Return a reference to the QUIC connection (for stream management).
    pub fn connection(&self) -> &quinn::Connection {
        &self.connection
    }

    /// Return a reference to the QUIC endpoint.
    pub fn endpoint(&self) -> &quinn::Endpoint {
        &self.endpoint
    }

    /// Construct a `QuicTransport` from pre-existing parts.
    ///
    /// Used when accepting multiple connections from a shared endpoint.
    pub fn from_parts(
        endpoint: quinn::Endpoint,
        connection: quinn::Connection,
        send: quinn::SendStream,
        recv: quinn::RecvStream,
        peer: String,
    ) -> Self {
        Self {
            endpoint,
            connection,
            send,
            recv,
            peer,
            write_buf: Vec::with_capacity(8192),
            flush_threshold: 65536, // safe default
            read_buf: Vec::with_capacity(READ_BATCH),
            read_pos: 0,
            prof_write_us: 0,
            prof_write_calls: 0,
            prof_write_bytes: 0,
            prof_read_us: 0,
            prof_read_calls: 0,
            prof_read_bytes: 0,
        }
    }
}

impl Transport for QuicTransport {
    fn peer_ident(&self) -> &str {
        &self.peer
    }

    fn close(&mut self) -> Result<()> {
        // Flush any remaining buffered data, then finish the stream.
        self.flush_writes()
            .map_err(|e| anyhow::anyhow!("QUIC flush before close: {e}"))?;
        // Finish the send stream so the server sees EOF.
        self.send.finish()?;
        // Brief yield so the I/O worker transmits the FIN frame.
        quic_runtime().block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        });

        // ── Profiling report ────────────────────────────────────
        let w_us = self.prof_write_us;
        let w_calls = self.prof_write_calls;
        let w_bytes = self.prof_write_bytes;
        let r_us = self.prof_read_us;
        let r_calls = self.prof_read_calls;
        let r_bytes = self.prof_read_bytes;
        if false && (w_calls > 0 || r_calls > 0) {
            eprintln!(
                "  QUIC profile: write {} calls / {:.1} MiB / {:.1}ms avg {:.1}μs/call; \
                 read {} calls / {:.1} MiB / {:.1}ms avg {:.1}μs/call",
                w_calls, w_bytes as f64 / 1_048_576.0,
                w_us as f64 / 1000.0,
                w_us as f64 / w_calls.max(1) as f64,
                r_calls, r_bytes as f64 / 1_048_576.0,
                r_us as f64 / 1000.0,
                r_us as f64 / r_calls.max(1) as f64,
            );
        }

        Ok(())
    }
}

// ── Server-side ─────────────────────────────────────────────────

/// Accept an incoming QUIC connection.
///
/// `cfg` controls MTU, flow-control windows, and idle timeout
/// (applied to each accepted connection).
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

    let rt = quic_runtime();

    // Parse PEM certificate
    let cert_pem_str = std::str::from_utf8(cert_pem)?;
    let cert_parsed = parse(cert_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse cert PEM: {e}"))?;
    let cert_der = rustls::pki_types::CertificateDer::from(cert_parsed.contents().to_vec());

    // Parse PEM private key
    let key_pem_str = std::str::from_utf8(key_pem)?;
    let key_parsed = parse(key_pem_str)
        .map_err(|e| anyhow::anyhow!("failed to parse key PEM: {e}"))?;
    let key_der = rustls::pki_types::PrivateKeyDer::from(
        rustls::pki_types::PrivatePkcs8KeyDer::from(key_parsed.contents().to_vec()),
    );

    // Build rustls server config
    let tls_config = Arc::new(
        rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .context("failed to build TLS server config")?,
    );

    let quic_server_config = QuicServerConfig::try_from(tls_config)
        .map_err(|e| anyhow::anyhow!("failed to create QUIC server config: {e}"))?;

    let transport_config = build_transport_config(cfg);
    let mut server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_server_config));
    server_config.transport_config(Arc::new(transport_config));

    let (endpoint, connection, send, recv, peer) = rt.block_on(async {
        let socket = UdpSocket::bind(listen_addr)
            .context("failed to bind QUIC server UDP socket")?;
        tune_udp_socket(&socket, cfg);

        let endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            Some(server_config),
            socket,
            Arc::new(quinn::TokioRuntime),
        )
        .context("failed to create QUIC server endpoint")?;

        // Accept connection (5s timeout)
        let incoming = tokio::time::timeout(Duration::from_secs(5), endpoint.accept())
            .await
            .context("QUIC server accept timed out")?
            .context("QUIC server endpoint closed unexpectedly")?;

        let connection = tokio::time::timeout(Duration::from_secs(5), incoming.into_future())
            .await
            .context("QUIC handshake timed out")?
            .context("QUIC handshake failed")?;

        let peer = connection.remote_address().to_string();

        // Accept the bidirectional stream (with signal byte)
        let (send, mut recv) = tokio::time::timeout(Duration::from_secs(5), connection.accept_bi())
            .await
            .context("accept_bi timed out")?
            .map_err(|e| anyhow::anyhow!("accept_bi failed (peer {peer}): {e:#}"))?;

        // Read the client's 1-byte stream-open signal
        let mut signal = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(5), recv.read(&mut signal))
            .await
            .context("stream-open signal timed out")?
            .map_err(|e| anyhow::anyhow!("stream-open signal error: {e}"))?;

        Ok::<_, anyhow::Error>((endpoint, connection, send, recv, peer))
    })?;

    Ok(QuicTransport {
        endpoint,
        connection,
        send,
        recv,
        peer,
        write_buf: Vec::with_capacity(8192),
        flush_threshold: cfg.flush_threshold,
        read_buf: Vec::with_capacity(READ_BATCH),
        read_pos: 0,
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
        let _ = rustls::crypto::ring::default_provider().install_default();

        let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
        let cert_pem = cert.cert.pem().into_bytes();
        let key_pem = cert.key_pair.serialize_pem().into_bytes();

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

        std::thread::sleep(Duration::from_millis(200));

        let mut client = QuicTransport::connect("127.0.0.1", port, None, &QuicConfig::fast())
            .expect("QUIC client connect");

        let mut buf = Vec::new();
        client.read_to_end(&mut buf).expect("QUIC read");
        assert_eq!(&buf, b"Hello QUIC!", "unexpected data from QUIC server");
        client.close().expect("QUIC client close");

        server.join().unwrap();
    }
}
