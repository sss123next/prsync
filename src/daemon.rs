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

    if args.no_tls {
        run_tcp_daemon(listen_addr, args)
    } else {
        run_tls_daemon(listen_addr, args)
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

/// Handle a single connection: exchange Hello, then receive files.
fn handle_connection(
    transport: &mut dyn Transport,
    args: &Args,
) -> Result<()> {
    // Receive Hello from sender
    let hello_buf = read_frame(transport)?;
    let (hello_frame, _) = decode_frame(&hello_buf)
        .context("failed to decode Hello frame")?;

    let (version, capabilities) = match hello_frame {
        Frame::Hello { version, capabilities } => (version, capabilities),
        other => {
            // Send error
            let error = Frame::Error {
                code: 1,
                message: format!("expected Hello, got {other}"),
            };
            let encoded = encode_frame(&error)?;
            transport.write_all(&encoded)?;
            transport.flush()?;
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

    // Create destination root directory
    let dest_root = PathBuf::from(&args.dest);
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
