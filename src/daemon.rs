//! Daemon/server mode — listens for incoming prsync connections.
//!
//! The daemon accepts TCP or TLS connections and acts as a receiver,
//! handling file manifests and chunk data from remote senders.

use std::path::PathBuf;

use anyhow::{Context, Result};

use prsync::cli::args::Args;
use prsync::transfer::proto::codec::{decode_frame, encode_frame};
use prsync::transfer::proto::frame::Frame;
use prsync::transfer::transport::Transport;

/// Run the daemon: bind to listen address, accept connections, handle sync.
pub fn run_daemon(args: &Args) -> Result<()> {
    let listen_addr = &args.listen;

    eprintln!("prsync: daemon starting on {listen_addr}");

    if args.quic {
        eprintln!("prsync: QUIC daemon mode requested but not yet implemented, falling back to TCP");
        run_tcp_daemon(listen_addr, args)
    } else if args.tls {
        run_tls_daemon(listen_addr, args)
    } else {
        run_tcp_daemon(listen_addr, args)
    }
}

/// Run a plain TCP daemon.
fn run_tcp_daemon(addr: &str, args: &Args) -> Result<()> {
    let listener = std::net::TcpListener::bind(addr)
        .with_context(|| format!("failed to bind to {addr}"))?;

    eprintln!("prsync: listening on tcp://{addr}");

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("prsync: accept error: {e}");
                continue;
            }
        };

        stream.set_nodelay(true)?;
        let peer = stream.peer_addr().ok();

        if args.verbose {
            eprintln!(
                "prsync: connection from {}",
                peer.map(|p| p.to_string()).unwrap_or_default()
            );
        }

        let mut transport = prsync::transfer::transport::tcp::TcpTransport::from_stream(stream);
        if let Err(e) = handle_connection(&mut transport, args) {
            eprintln!(
                "prsync: connection handler error ({}): {e:#}",
                transport.peer_ident()
            );
        }
        transport.close().ok();
    }

    Ok(())
}

/// Run a TLS daemon (self-signed cert generated on first run).
fn run_tls_daemon(addr: &str, args: &Args) -> Result<()> {
    // Generate or load a self-signed certificate
    let (cert, key) = load_or_generate_cert()?;

    let listener = std::net::TcpListener::bind(addr)
        .with_context(|| format!("failed to bind to {addr}"))?;

    eprintln!("prsync: listening on tls://{addr}");
    eprintln!(
        "prsync: server fingerprint: {}",
        fingerprint_hex(&cert)
    );

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("prsync: accept error: {e}");
                continue;
            }
        };

        stream.set_nodelay(true)?;
        let peer = stream.peer_addr().ok();

        // Wrap in TLS
        let tls_conn = match prsync::transfer::transport::tls::accept_tls(stream, &cert, &key) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("prsync: TLS handshake failed: {e}");
                continue;
            }
        };

        let mut transport = tls_conn;

        if args.verbose {
            eprintln!(
                "prsync: TLS connection from {}",
                peer.map(|p| p.to_string()).unwrap_or_default()
            );
        }

        if let Err(e) = handle_connection(&mut transport, args) {
            eprintln!(
                "prsync: connection handler error ({}): {e:#}",
                transport.peer_ident()
            );
        }
        transport.close().ok();
    }

    Ok(())
}

/// Handle a single connection: detect protocol, then handle accordingly.
fn handle_connection(
    transport: &mut dyn Transport,
    args: &Args,
) -> Result<()> {
    // Read first 5 bytes to detect protocol:
    // - prsync Hello: [length: u32 LE][tag: 0x01]
    // - rsync banner: "@RSYN"
    let mut peek_buf = [0u8; 5];
    transport
        .read_exact(&mut peek_buf)
        .context("failed to read protocol detection bytes")?;

    // Check for rsync banner (@RSYNCD: ...)
    if &peek_buf[..5] == b"@RSYN" {
        return handle_rsync_connection(transport, &peek_buf, args);
    }

    // Otherwise, treat as prsync native protocol.
    // We already read the first 5 bytes of what should be a Hello frame.
    // Construct the full frame by reading the remaining payload.
    // The 5 bytes we have are: 4 bytes length (little-endian) + 1 byte tag.
    let frame_len = u32::from_le_bytes([
        peek_buf[0], peek_buf[1], peek_buf[2], peek_buf[3],
    ]) as usize;
    let tag = peek_buf[4];

    // Verify it's a Hello frame
    if tag != 0x01 {
        send_error_frame(transport, 1, &format!(
            "expected Hello frame (tag 0x01), got tag {:#04x}", tag
        ))?;
        anyhow::bail!("expected Hello frame, got tag {:#04x}", tag);
    }

    // Read the remaining frame payload
    let payload_len = if frame_len >= 1 { frame_len - 1 } else { 0 };
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        transport
            .read_exact(&mut payload)
            .context("failed to read Hello frame payload")?;
    }

    // Reconstruct the full frame for decode_frame
    let mut full_frame = Vec::with_capacity(5 + payload_len);
    full_frame.extend_from_slice(&peek_buf[..5]);
    full_frame.extend_from_slice(&payload);

    let (hello_frame, _) = decode_frame(&full_frame)
        .context("failed to decode Hello frame")?;

    let (version, capabilities) = match hello_frame {
        Frame::Hello { version, capabilities } => (version, capabilities),
        other => {
            send_error_frame(transport, 1, &format!("expected Hello, got {other}"))?;
            anyhow::bail!("expected Hello, got {other}");
        }
    };

    if args.verbose {
        eprintln!(
            "prsync: peer {} v{}, capabilities: {:?}",
            transport.peer_ident(),
            version,
            capabilities
        );
    }

    // Send Hello response
    let hello_resp = Frame::Hello {
        version: 1,
        capabilities: vec!["native-v1".to_string()],
    };
    let encoded = encode_frame(&hello_resp)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    // Process native prsync protocol
    handle_prsync_files(transport, args)
}

/// Handle an rsync client connection — respond with rsync daemon greeting.
fn handle_rsync_connection(
    transport: &mut dyn Transport,
    first_bytes: &[u8; 5],
    _args: &Args,
) -> Result<()> {
    // Read the rest of the @RSYNCD: greeting line
    let mut banner = first_bytes.to_vec(); // "@RSYN"
    let mut buf = [0u8; 1];

    // Read until newline
    loop {
        if transport.read_exact(&mut buf).is_err() {
            break;
        }
        banner.push(buf[0]);
        if buf[0] == b'\n' {
            break;
        }
    }

    let banner_str = String::from_utf8_lossy(&banner);
    let client_version = banner_str
        .trim_start_matches("@RSYNCD:")
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u32>()
        .unwrap_or(31);

    eprintln!(
        "prsync: rsync client v{} connected — compat mode not fully implemented",
        client_version,
    );

    // Respond with our rsync protocol version
    let greeting = format!("@RSYNCD: {}\n", client_version.min(31));
    transport.write_all(greeting.as_bytes())?;
    transport.flush()?;

    // For now, report that rsync daemon mode is not yet implemented.
    // The rsync client expects either:
    // 1. A list of modules: "@RSYNC: <name> <comment>\n" ... "@RSYNCD: EXIT\n"
    // 2. Or directly "@RSYNCD: EXIT\n" to close
    //
    // We send EXIT to gracefully close the connection.
    let exit_msg = format!("@RSYNCD: EXIT\n");
    transport.write_all(exit_msg.as_bytes())?;
    transport.flush()?;

    eprintln!(
        "prsync: rsync daemon compat not yet implemented, sent EXIT to peer"
    );

    Ok(())
}

/// Process files after prsync native handshake.
fn handle_prsync_files(
    transport: &mut dyn Transport,
    args: &Args,
) -> Result<()> {
    // Create destination root directory
    let dest_root = PathBuf::from(args.dest());
    if !dest_root.exists() {
        std::fs::create_dir_all(&dest_root)
            .with_context(|| format!("failed to create dest root: {}", dest_root.display()))?;
    }

    // Receive files until EndOfTree
    loop {
        let frame_buf = match read_frame_optional(transport) {
            Some(buf) => buf,
            None => {
                if args.verbose {
                    eprintln!("prsync: connection closed by peer");
                }
                break;
            }
        };

        let (frame, _) = decode_frame(&frame_buf)
            .context("failed to decode frame in daemon")?;

        match frame {
            Frame::EndOfTree => {
                if args.verbose {
                    eprintln!("prsync: end of tree — sync complete");
                }
                break;
            }
            Frame::FileManifest(info) => {
                // Compute full destination path
                let dest_path = if info.path.starts_with('/') {
                    // Absolute path in manifest — map under dest root
                    let rel = info.path.trim_start_matches('/');
                    dest_root.join(rel)
                } else {
                    dest_root.join(&info.path)
                };

                if args.verbose {
                    eprintln!(
                        "prsync: receiving {} ({} chunks, {})",
                        info.path,
                        info.chunks.len(),
                        bytes_human(info.size),
                    );
                }

                prsync::transfer::receiver::receive_file_from_manifest(
                    transport,
                    &dest_path,
                    &info,
                    args.compress,
                    prsync::compress::CompressionAlgo::from_str(&args.compress_choice)
                        .unwrap_or(prsync::compress::CompressionAlgo::Lz4),
                    args.compress_level,
                )?;
            }
            Frame::Error { code, message } => {
                eprintln!("prsync: peer error {code}: {message}");
                break;
            }
            other => {
                if args.verbose {
                    eprintln!("prsync: unexpected frame: {other} (ignored)");
                }
            }
        }
    }

    Ok(())
}

/// Send an error frame to the peer.
fn send_error_frame(
    transport: &mut dyn Transport,
    code: u32,
    message: &str,
) -> Result<()> {
    let error = Frame::Error {
        code,
        message: message.to_string(),
    };
    let encoded = encode_frame(&error)?;
    transport.write_all(&encoded)?;
    transport.flush()?;
    Ok(())
}

/// Load or generate a self-signed TLS certificate.
fn load_or_generate_cert() -> Result<(Vec<u8>, Vec<u8>)> {
    // For now, generate a self-signed cert on each run using rcgen.
    // In production, this should persist and reuse.
    let cert_pem = generate_self_signed_cert()?;
    Ok(cert_pem)
}

/// Generate a self-signed certificate using rcgen.
fn generate_self_signed_cert() -> Result<(Vec<u8>, Vec<u8>)> {
    // We use rcgen to generate a self-signed cert at runtime.
    // This requires the rcgen crate.
    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()])
        .map_err(|e| anyhow::anyhow!("failed to generate cert: {e}"))?;

    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    Ok((cert_pem.into_bytes(), key_pem.into_bytes()))
}

/// Compute SHA-256 fingerprint of a DER certificate and return as hex.
fn fingerprint_hex(cert_pem: &[u8]) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(cert_pem);
    hex::encode(hasher.finalize())
}

/// Read a complete frame: 4-byte length prefix + payload.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .context("failed to read frame length")?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut frame_buf[4..])
        .context("failed to read frame payload")?;
    Ok(frame_buf)
}

/// Read a frame, returning `None` on EOF.
fn read_frame_optional(transport: &mut dyn Transport) -> Option<Vec<u8>> {
    read_frame(transport).ok()
}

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
