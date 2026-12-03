//! Daemon/server mode — listens for incoming prsync connections.
//!
//! The daemon accepts TCP or TLS connections and acts as a receiver,
//! handling file manifests and chunk data from remote senders.

use anyhow::{Context, Result};

use prsync::cli::args::Args;
use prsync::transfer::proto::codec::{decode_frame, encode_frame};
use prsync::transfer::proto::frame::Frame;
use prsync::transfer::transport::Transport;
use prsync::transfer::transport::stdio::StdioTransport;

/// Run the daemon: bind to listen address, accept connections, handle sync.
///
/// In `--server` mode, runs over stdin/stdout (SSH tunnel).
/// In normal daemon mode, binds to a TCP/TLS address.
pub fn run_daemon(args: &Args) -> Result<()> {
    if args.server {
        return run_server_mode(args);
    }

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

/// Run in server mode: read/write prsync protocol over stdin/stdout.
///
/// This is the SSH tunnel equivalent of `rsync --server`. The process
/// reads prsync frames from stdin, processes them (receives files,
/// writes to disk), and writes response frames to stdout.
///
/// The destination path defaults to the current directory when not
/// specified via the DEST positional argument.
fn run_server_mode(args: &Args) -> Result<()> {
    let mut transport = StdioTransport::new("stdio");

    eprintln!("prsync: server mode — handling connection via stdin/stdout");

    // Resolve destination path from --dest or positional DEST, fallback to CWD.
    // The dest may come via --dest from SSH tunnel command, or as positional DEST
    // if the user invoked `prsync --server --daemon /path` directly.
    let dest = args.effective_dest_path();
    let server_args = Args {
        dest: Some(dest.to_string_lossy().to_string()),
        ..args.clone()
    };

    // Handle a single connection — same logic as the daemon's
    // connection handler but with a StdioTransport.
    handle_connection(&mut transport, &server_args)
}

/// Run a plain TCP daemon.
fn run_tcp_daemon(addr: &str, args: &Args) -> Result<()> {
    let listener = bind_tcp_first_available(addr)
        .with_context(|| format!("failed to bind to {addr}"))?;

    let local_addr = listener.local_addr()?;
    eprintln!("prsync: listening on tcp://{}", local_addr);

    // Print machine-parseable port for SSH orchestration
    println!("PRSYNC_PORT: {}", local_addr.port());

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

        if args.oneshot {
            eprintln!("prsync: oneshot — exiting after one connection");
            break;
        }
    }

    Ok(())
}

/// Try to bind a TCP listener to the requested address; on EADDRINUSE
/// fall back to port 0 (OS-assigned) on the same interface.
///
/// This avoids failing when a previous daemon instance is still holding
/// the port.  The caller reads the actual port from `listener.local_addr()`.
fn bind_tcp_first_available(addr: &str) -> std::io::Result<std::net::TcpListener> {
    match std::net::TcpListener::bind(addr) {
        Ok(listener) => return Ok(listener),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("prsync: port {addr} is busy, trying OS-assigned port");
        }
        Err(e) => return Err(e),
    }

    // Parse the address to extract host part, replace port with 0.
    // If parsing fails, try binding to 0.0.0.0:0 as a last resort.
    let host = if let Some(host_end) = addr.rfind(':') {
        let host_part = &addr[..host_end];
        // Handle IPv6: the last colon might be inside brackets or not.
        // If host_part starts with '[', keep the brackets.
        if host_part.contains(':') {
            // IPv6 without brackets — wrap it
            format!("[{host_part}]:0")
        } else {
            format!("{host_part}:0")
        }
    } else {
        "0.0.0.0:0".to_string()
    };

    std::net::TcpListener::bind(&host)
}

/// Run a TLS daemon (self-signed cert generated on first run).
fn run_tls_daemon(addr: &str, args: &Args) -> Result<()> {
    // Generate or load a self-signed certificate
    let (cert, key) = load_or_generate_cert()?;

    let listener = bind_tcp_first_available(addr)
        .with_context(|| format!("failed to bind TLS listener to {addr}"))?;

    let local_addr = listener.local_addr()?;
    eprintln!("prsync: listening on tls://{}", local_addr);

    // Print machine-parseable port for SSH orchestration
    println!("PRSYNC_PORT: {}", local_addr.port());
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

        if args.oneshot {
            eprintln!("prsync: oneshot — exiting after one connection");
            break;
        }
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
    // We already read the first 5 bytes of what should be a Hello frame
    // (or a Negotiate frame).
    let frame_len = u32::from_le_bytes([
        peek_buf[0], peek_buf[1], peek_buf[2], peek_buf[3],
    ]) as usize;
    let tag = peek_buf[4];

    // ── Handle Negotiate frame (auto-negotiation) ──────────────
    let mut negotiated: Option<prsync::transfer::negotiate::NegotiatedSettings> = None;

    if tag == 0x13 {
        // Read remaining Negotiate payload
        let payload_len = if frame_len >= 1 { frame_len - 1 } else { 0 };
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            transport
                .read_exact(&mut payload)
                .context("failed to read Negotiate frame payload")?;
        }

        // Reconstruct full Negotiate frame and decode it directly
        // (we already have the first 5 bytes + remaining payload).
        let mut already_read = Vec::with_capacity(5 + payload_len);
        already_read.extend_from_slice(&peek_buf[..5]);
        already_read.extend_from_slice(&payload);

        let (nego_frame, _) = decode_frame(&already_read)
            .context("failed to decode Negotiate frame")?;
        let remote = prsync::transfer::negotiate::parse_negotiate_frame(&nego_frame)
            .context("expected Negotiate frame")?;

        // Run local benchmarks and respond
        let local = prsync::transfer::negotiate::run_cpu_benchmarks();
        let peer_addr = transport.peer_ident();
        let link = prsync::transfer::negotiate::detect_link_speed(&peer_addr, args.target_speed);

        if args.verbose {
            eprintln!(
                "prsync: negotiate: peer {} cores, xxh128 {} MB/s — local {} cores",
                remote.cpu_cores,
                remote.hash_xxh128_mbps as u64,
                local.cpu_cores,
            );
        }

        // Send our Negotiate frame back
        let resp_frame = prsync::transfer::negotiate::build_negotiate_frame(&local, &link);
        let resp_encoded = encode_frame(&resp_frame)?;
        transport.write_all(&resp_encoded)?;
        transport.flush()?;

        // Effective link speed = min(local iface, peer iface, user override)
        let effective_link_mbps = match args.target_speed {
            Some(s) => s,
            None => link.mbps.min(remote.link_speed_mbps),
        };

        let settings = prsync::transfer::negotiate::negotiate(&local, &remote, effective_link_mbps, args);

        eprintln!(
            "prsync: negotiated: parallel={} compress={} {} l{} hash={} chunk={}",
            settings.parallel,
            settings.compress,
            settings.compress_algo,
            settings.compress_level,
            settings.hash_algo,
            settings.chunk_target,
        );
        negotiated = Some(settings);

        // After negotiation, expect Hello frame next
        let mut hello_peek = [0u8; 5];
        transport
            .read_exact(&mut hello_peek)
            .context("failed to read Hello frame length after negotiate")?;
        let hello_len = u32::from_le_bytes([
            hello_peek[0], hello_peek[1], hello_peek[2], hello_peek[3],
        ]) as usize;
        let hello_tag = hello_peek[4];
        if hello_tag != 0x01 {
            send_error_frame(transport, 1, &format!(
                "expected Hello after Negotiate, got tag {:#04x}", hello_tag
            ))?;
            anyhow::bail!("expected Hello after Negotiate, got tag {:#04x}", hello_tag);
        }
        let hello_plen = if hello_len >= 1 { hello_len - 1 } else { 0 };
        let mut hello_payload = vec![0u8; hello_plen];
        if hello_plen > 0 {
            transport
                .read_exact(&mut hello_payload)
                .context("failed to read Hello frame payload")?;
        }
        let mut hello_full = Vec::with_capacity(5 + hello_plen);
        hello_full.extend_from_slice(&hello_peek[..5]);
        hello_full.extend_from_slice(&hello_payload);
        let (hello_frame, _) = decode_frame(&hello_full)
            .context("failed to decode Hello frame after negotiate")?;
        let (version, capabilities) = match hello_frame {
            Frame::Hello { version, capabilities } => (version, capabilities),
            _ => {
                anyhow::bail!("expected Hello frame after Negotiate");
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
    } else if tag == 0x01 {
        // Hello frame (no negotiation)
        let payload_len = if frame_len >= 1 { frame_len - 1 } else { 0 };
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            transport
                .read_exact(&mut payload)
                .context("failed to read Hello frame payload")?;
        }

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
    } else {
        send_error_frame(transport, 1, &format!(
            "expected Hello (0x01) or Negotiate (0x13), got tag {:#04x}", tag
        ))?;
        anyhow::bail!("expected Hello or Negotiate, got tag {:#04x}", tag);
    }

    // Process native prsync protocol with negotiated settings.
    // Note: we do NOT send a Hello response back — the receiver (push)
    // path never reads it, and the receiver (pull) path gets its initial
    // Hello from the first frame read in run_receiver directly.
    // Sending an unsolicited Hello response would confuse the sender.
    handle_prsync_files(transport, args, negotiated.as_ref())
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
    negotiated: Option<&prsync::transfer::negotiate::NegotiatedSettings>,
) -> Result<()> {
    // Resolve effective settings: negotiated overrides explicit args
    let effective_compress = negotiated
        .map(|s| s.compress)
        .unwrap_or_else(|| args.compress);

    let effective_algo = negotiated
        .and_then(|s| prsync::compress::CompressionAlgo::from_str(&s.compress_algo))
        .unwrap_or_else(|| {
            prsync::compress::CompressionAlgo::from_str(&args.compress_choice)
                .unwrap_or(prsync::compress::CompressionAlgo::Lz4)
        });

    let effective_level = negotiated
        .map(|s| s.compress_level)
        .unwrap_or(args.compress_level);

    // Create destination root directory using effective dest
    let dest_root = args.effective_dest_path();
    if !dest_root.exists() {
        std::fs::create_dir_all(&dest_root)
            .with_context(|| format!("failed to create dest root: {}", dest_root.display()))?;
    }

    // Receive files until EndOfTree
    let mut file_count = 0usize;
    let mut received_paths: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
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
            Frame::BatchFileList { files } => {
                // ── Batch mode: process all manifests at once ───
                let batch_count = files.len();
                let mut results = Vec::with_capacity(batch_count);

                // Phase 1: plan every file, build response
                for info in &files {
                    // Track received path for --delete
                    received_paths.insert(info.path.trim_start_matches('/').into());

                    // Compute full destination path
                    let dest_path = if info.path.starts_with('/') {
                        let rel = info.path.trim_start_matches('/');
                        dest_root.join(rel)
                    } else {
                        dest_root.join(&info.path)
                    };

                    // Compute what's needed for this file
                    let plan = match prsync::transfer::receiver::compute_file_plan(&dest_path, info) {
                        Ok(p) => p,
                        Err(e) => {
                            eprintln!("prsync: error planning receive for {}: {e:#}", info.path);
                            results.push(prsync::transfer::proto::frame::BatchEntry::Complete { status: 1 });
                            continue;
                        }
                    };

                    if plan.all_present() {
                        results.push(prsync::transfer::proto::frame::BatchEntry::Complete { status: 0 });
                    } else {
                        results.push(prsync::transfer::proto::frame::BatchEntry::ChunkRequest {
                            chunk_hashes: plan.request_hashes,
                        });
                    }
                }

                // Phase 2: send batch response (clone results — still needed below)
                let response = prsync::transfer::proto::frame::Frame::BatchFileResponse { results: results.clone() };
                let encoded = prsync::transfer::proto::codec::encode_frame(&response)
                    .context("encode BatchFileResponse")?;
                transport.write_all(&encoded)?;
                transport.flush()?;

                // Phase 3: receive files that need chunks
                for (i, info) in files.iter().enumerate() {
                    // Skip already-complete files (Complete entry in response).
                    // For 0-byte files that don't exist on disk, create them.
                    let needs_chunks = match results[i] {
                        prsync::transfer::proto::frame::BatchEntry::ChunkRequest { .. } => true,
                        prsync::transfer::proto::frame::BatchEntry::Complete { .. } => false,
                    };
                    if !needs_chunks {
                        // Create empty files that don't exist yet
                        if info.size == 0 && info.chunks.is_empty() {
                            let dest_path = if info.path.starts_with('/') {
                                let rel = info.path.trim_start_matches('/');
                                dest_root.join(rel)
                            } else {
                                dest_root.join(&info.path)
                            };
                            if !dest_path.exists() {
                                if let Some(parent) = dest_path.parent() {
                                    std::fs::create_dir_all(parent).ok();
                                }
                                if let Err(e) = std::fs::write(&dest_path, &[]) {
                                    eprintln!("prsync: error creating empty file {}: {e}", info.path);
                                } else if args.verbose {
                                    eprintln!("prsync: created empty file {}", info.path);
                                }
                            }
                        }
                        continue;
                    }

                    let dest_path = if info.path.starts_with('/') {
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

                    let prog = prsync::utils::progress::FileProgress::start(
                        args.progress,
                        &info.path,
                        info.size,
                        file_count + 1,
                        0,
                        args.human_readable,
                    );

                    if let Err(e) = prsync::transfer::receiver::receive_file_from_manifest(
                        transport,
                        &dest_path,
                        info,
                        effective_compress,
                        effective_algo,
                        effective_level,
                        prog.as_ref(),
                        true, // batch_mode — skip initial response send
                    ) {
                        eprintln!("prsync: error receiving {}: {e:#}", info.path);
                        break;
                    }
                    file_count += 1;
                }
                // Batch complete — main loop continues to expect EndOfTree
            }
            Frame::DirBatch { entries } => {
                // ── DirBatch: compare metadata, respond with change vector ──
                let mut changed = Vec::with_capacity(entries.len());
                for entry in &entries {
                    let clean = entry.path.trim_start_matches('/');
                    let dest_path = dest_root.join(clean);

                    let is_changed = match dest_path.metadata() {
                        Ok(meta) => {
                            let local_size = meta.len();
                            let local_mtime = meta
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            // Changed if size or mtime differ
                            local_size != entry.size || local_mtime != entry.mtime
                        }
                        Err(_) => true, // file does not exist → changed
                    };
                    changed.push(is_changed);
                }

                let response = prsync::transfer::proto::frame::Frame::DirBatchResponse { changed };
                let encoded = prsync::transfer::proto::codec::encode_frame(&response)
                    .context("encode DirBatchResponse")?;
                transport.write_all(&encoded)?;
                transport.flush()?;
            }
            Frame::TinyBatch { files } => {
                // ── Tiny batch: write all tiny files, one fsync at end ───
                if args.verbose {
                    eprintln!("prsync: processing TinyBatch with {} files", files.len());
                }

                // Track created parent directories to avoid redundant syscalls
                let mut created_dirs: std::collections::HashSet<std::path::PathBuf> =
                    std::collections::HashSet::new();

                for entry in &files {
                    // Resolve destination path
                    let clean = entry.path.trim_start_matches('/');
                    let dest_path = dest_root.join(clean);

                    // Track for --delete
                    received_paths.insert(entry.path.trim_start_matches('/').into());

                    // Check if file already has matching mtime + size
                    if let Ok(meta) = dest_path.metadata() {
                        let local_mtime = meta.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        if local_mtime == entry.mtime && meta.len() == entry.data.len() as u64 {
                            if args.verbose {
                                eprintln!("prsync:   up-to-date {}", entry.path);
                            }
                            continue;
                        }
                    }

                    // Create parent directory (once per unique parent)
                    if let Some(parent) = dest_path.parent() {
                        if created_dirs.insert(parent.to_path_buf()) {
                            std::fs::create_dir_all(parent).ok();
                        }
                    }

                    // Write file content
                    if let Err(e) = std::fs::write(&dest_path, &entry.data) {
                        eprintln!("prsync: error writing tiny file {}: {e}", entry.path);
                        continue;
                    }

                    // Set permissions
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        if let Err(e) = std::fs::set_permissions(
                            &dest_path,
                            std::fs::Permissions::from_mode(entry.mode),
                        ) {
                            eprintln!("prsync: warning: failed to set mode for {}: {e}", entry.path);
                        }
                    }

                    // Set mtime via utimensat
                    let secs = entry.mtime as i64;
                    let times = [
                        libc::timespec {
                            tv_sec: 0,
                            tv_nsec: libc::UTIME_OMIT, // atime unchanged
                        },
                        libc::timespec {
                            tv_sec: secs,
                            tv_nsec: 0,
                        },
                    ];
                    let cpath = std::ffi::CString::new(dest_path.as_os_str().as_encoded_bytes())
                        .unwrap_or_default();
                    if !cpath.as_bytes().is_empty() {
                        let ret = unsafe {
                            libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0)
                        };
                        if ret != 0 && args.verbose {
                            eprintln!("prsync: warning: failed to set mtime for {}: {}",
                                entry.path, std::io::Error::last_os_error());
                        }
                    }

                    if args.verbose || args.itemize_changes {
                        eprintln!("  tiny  {}", entry.path);
                    }
                }

                // Single fsync on destination root for all tiny files
                if !files.is_empty() {
                    if let Ok(dir) = std::fs::File::open(&dest_root) {
                        dir.sync_all().ok();
                    }
                }
            }
            Frame::FileManifest(info) => {
                file_count += 1;

                // Track received path for --delete
                received_paths.insert(info.path.trim_start_matches('/').into());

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

                let prog = prsync::utils::progress::FileProgress::start(
                    args.progress,
                    &info.path,
                    info.size,
                    file_count,
                    0, // total files unknown until EndOfTree
                    args.human_readable,
                );

                if let Err(e) = prsync::transfer::receiver::receive_file_from_manifest(
                    transport,
                    &dest_path,
                    &info,
                    effective_compress,
                    effective_algo,
                    effective_level,
                    prog.as_ref(),
                    false,
                ) {
                    eprintln!("prsync: error receiving {}: {e:#}", info.path);
                    break;
                }
            }
            Frame::HardLink { path, link_target } => {
                // Track for --delete
                received_paths.insert(path.trim_start_matches('/').into());

                // Resolve destination path
                let dest_path = if path.starts_with('/') {
                    let rel = path.trim_start_matches('/');
                    dest_root.join(rel)
                } else {
                    dest_root.join(&path)
                };

                // Resolve the target (already transferred file)
                let target_path = if link_target.starts_with('/') {
                    let rel = link_target.trim_start_matches('/');
                    dest_root.join(rel)
                } else {
                    dest_root.join(&link_target)
                };

                // Create parent directories
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent).ok();
                }

                if let Err(e) = std::fs::hard_link(&target_path, &dest_path) {
                    eprintln!("prsync: error hard-linking {} -> {}: {e}",
                        target_path.display(), dest_path.display());
                } else if args.verbose {
                    eprintln!("prsync: hardlink {} <- {}", dest_path.display(), target_path.display());
                }
            }
            Frame::Symlink { path, target } => {
                let dest_path = if path.starts_with('/') {
                    let rel = path.trim_start_matches('/');
                    dest_root.join(rel)
                } else {
                    dest_root.join(&path)
                };

                // Track for --delete
                received_paths.insert(path.trim_start_matches('/').into());

                // Create parent directories
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent).ok();
                }

                // Remove existing file/symlink if present
                if dest_path.exists() || dest_path.is_symlink() {
                    std::fs::remove_file(&dest_path).ok();
                }

                if let Err(e) = std::os::unix::fs::symlink(&target, &dest_path) {
                    eprintln!("prsync: error creating symlink {} -> {}: {e}",
                        dest_path.display(), target);
                } else if args.verbose {
                    eprintln!("prsync: symlink {} <- {}", dest_path.display(), target);
                }
            }
            Frame::Cancel { reason } => {
                eprintln!("prsync: transfer cancelled by peer: {reason}");
                break;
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

    // --delete: remove extraneous files from destination
    if args.delete && !args.dry_run && !received_paths.is_empty() {
        if dest_root.exists() {
            let deleted = super::delete_extraneous(&dest_root, &received_paths, args.verbose);
            if args.verbose && deleted > 0 {
                eprintln!("prsync: deleted {deleted} extraneous files from {}", dest_root.display());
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
