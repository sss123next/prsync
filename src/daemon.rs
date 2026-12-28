//! Daemon/server mode — listens for incoming prsync connections.
//!
//! The daemon accepts TCP or TLS connections and acts as a receiver,
//! handling file manifests and chunk data from remote senders.

use anyhow::{Context, Result};

use crate::cli::args::Args;
use crate::transfer::proto::codec::{check_frame_len, decode_frame, encode_frame};
use crate::transfer::proto::frame::{DirBatchEntry, FileInfo, Frame, SpecialKind, TinyEntry};
use crate::transfer::transport::stdio::StdioTransport;
use crate::transfer::transport::Transport;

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
        eprintln!(
            "prsync: QUIC daemon mode requested but not yet implemented, falling back to TCP"
        );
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
    let listener =
        bind_tcp_first_available(addr).with_context(|| format!("failed to bind to {addr}"))?;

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

        let mut transport = crate::transfer::transport::tcp::TcpTransport::from_stream(stream);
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
    eprintln!("prsync: server fingerprint: {}", fingerprint_hex(&cert));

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
        let tls_conn = match crate::transfer::transport::tls::accept_tls(stream, &cert, &key) {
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
fn handle_connection(transport: &mut dyn Transport, args: &Args) -> Result<()> {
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
    let tag = peek_buf[4];
    // Every branch below allocates from this length, and this runs before any
    // handshake completes — refuse a bogus prefix before spending memory.
    // (`read_frame_from_header` re-validates the Hello that follows a
    // Negotiate, whose header is read fresh here rather than peeked.)
    check_frame_len(
        u32::from_le_bytes([peek_buf[0], peek_buf[1], peek_buf[2], peek_buf[3]]) as usize,
    )?;

    // ── Handle Negotiate frame (auto-negotiation) ──────────────
    let mut negotiated: Option<crate::transfer::negotiate::NegotiatedSettings> = None;

    let (version, capabilities) = if tag == 0x13 {
        // The peer opted into auto-negotiation: decode its capabilities, run
        // our own benchmarks, reply, and only then read the Hello that always
        // follows.
        let nego_frame = read_frame_from_header(transport, &peek_buf, "Negotiate")?;
        let remote = crate::transfer::negotiate::parse_negotiate_frame(&nego_frame)
            .context("expected Negotiate frame")?;

        let local = crate::transfer::negotiate::run_cpu_benchmarks();
        let peer_addr = transport.peer_ident();
        let link = crate::transfer::negotiate::detect_link_speed(peer_addr, args.target_speed);

        if args.verbose {
            eprintln!(
                "prsync: negotiate: peer {} cores, xxh128 {} MB/s — local {} cores",
                remote.cpu_cores, remote.hash_xxh128_mbps as u64, local.cpu_cores,
            );
        }

        // Send our Negotiate frame back.
        let resp_frame = crate::transfer::negotiate::build_negotiate_frame(&local, &link);
        let resp_encoded = encode_frame(&resp_frame)?;
        transport.write_all(&resp_encoded)?;
        transport.flush()?;

        // Effective link speed = min(local iface, peer iface, user override)
        let effective_link_mbps = match args.target_speed {
            Some(s) => s,
            None => link.mbps.min(remote.link_speed_mbps),
        };

        let settings =
            crate::transfer::negotiate::negotiate(&local, &remote, effective_link_mbps, args);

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

        // After negotiation, the sender always sends a Hello frame.
        let mut hello_header = [0u8; 5];
        transport
            .read_exact(&mut hello_header)
            .context("failed to read Hello frame length after negotiate")?;
        if hello_header[4] != 0x01 {
            send_error_frame(
                transport,
                1,
                &format!(
                    "expected Hello after Negotiate, got tag {:#04x}",
                    hello_header[4]
                ),
            )?;
            anyhow::bail!(
                "expected Hello after Negotiate, got tag {:#04x}",
                hello_header[4]
            );
        }
        match read_frame_from_header(transport, &hello_header, "Hello")? {
            Frame::Hello {
                version,
                capabilities,
            } => (version, capabilities),
            _ => anyhow::bail!("expected Hello frame after Negotiate"),
        }
    } else if tag == 0x01 {
        // Hello frame, no negotiation.
        match read_frame_from_header(transport, &peek_buf, "Hello")? {
            Frame::Hello {
                version,
                capabilities,
            } => (version, capabilities),
            other => {
                send_error_frame(transport, 1, &format!("expected Hello, got {other}"))?;
                anyhow::bail!("expected Hello, got {other}");
            }
        }
    } else {
        send_error_frame(
            transport,
            1,
            &format!(
                "expected Hello (0x01) or Negotiate (0x13), got tag {:#04x}",
                tag
            ),
        )?;
        anyhow::bail!("expected Hello or Negotiate, got tag {:#04x}", tag);
    };

    if args.verbose {
        eprintln!(
            "prsync: peer {} v{}, capabilities: {:?}",
            transport.peer_ident(),
            version,
            capabilities
        );
    }

    // Protocol capability check: require MothCDC (v2+).
    // Old clients (v1, FastCDC) are rejected with a clear message.
    let mothcdc_ok = version >= crate::transfer::proto::frame::PROTOCOL_VERSION
        || capabilities.iter().any(|cap| cap == "mothcdc");
    if !mothcdc_ok {
        let msg = format!(
            "peer uses protocol v{version} (FastCDC), which is no longer supported. \
             Upgrade prsync on the remote host to the same version (protocol v{}, MothCDC).",
            crate::transfer::proto::frame::PROTOCOL_VERSION,
        );
        eprintln!("prsync: {}", &msg);
        send_error_frame(transport, 1, &msg)?;
        anyhow::bail!("{msg}");
    }

    // No Hello response is ever sent: the push receiver never reads one,
    // and the direction of a session is carried by the client's Hello
    // itself — a peer advertising the "pull" capability wants this
    // connection flipped around, so we serve our own root as a source.
    if capabilities.iter().any(|cap| cap == "pull") {
        return handle_prsync_pull(transport, args, negotiated.as_ref());
    }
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
    let exit_msg = "@RSYNCD: EXIT\n".to_string();
    transport.write_all(exit_msg.as_bytes())?;
    transport.flush()?;

    eprintln!("prsync: rsync daemon compat not yet implemented, sent EXIT to peer");

    Ok(())
}

/// Receive a pushed tree after the native handshake.
///
/// Runs the receiver-side frame loop (dirs, files, batches, links) until
/// `EndOfTree`, then flushes deferred directory metadata and applies
/// `--delete`.  The pull client reuses this exact machinery — its roles
/// are the daemon's mirrored, so one implementation speaks both sides.
///
/// # Errors
///
/// Transport, decode, or filesystem failures that leave the stream
/// unsynchronised.
pub fn handle_prsync_files(
    transport: &mut dyn Transport,
    args: &Args,
    negotiated: Option<&crate::transfer::negotiate::NegotiatedSettings>,
) -> Result<()> {
    // Resolve effective settings: negotiated overrides explicit args
    let effective_compress = negotiated
        .map(|s| s.compress)
        .unwrap_or_else(|| args.compress);

    let effective_algo = negotiated
        .and_then(|s| crate::compress::CompressionAlgo::from_name(&s.compress_algo))
        .unwrap_or_else(|| {
            crate::compress::CompressionAlgo::from_name(&args.compress_choice)
                .unwrap_or(crate::compress::CompressionAlgo::Lz4)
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

    // Every path in an incoming frame is chosen by the peer; confine all of
    // them to `dest_root` before touching the filesystem.
    let jail = crate::transfer::proto::security::PathJailer::new(&dest_root)?;

    let mut session = Session {
        args,
        jail,
        dest_root,
        compress: effective_compress,
        algo: effective_algo,
        level: effective_level,
        file_count: 0,
        received_paths: std::collections::HashSet::new(),
        pending_dir_meta: Vec::new(),
    };

    // Receive frames until the tree ends (`None` means the peer closed the
    // connection).  Each frame kind is handled by its `Session` method; a
    // handler reports whether the loop keeps going or the stream ended.
    while let Some(frame_buf) = read_frame_optional(transport, args.verbose) {
        let (frame, _) = decode_frame(&frame_buf).context("failed to decode frame in daemon")?;

        let flow = match frame {
            Frame::EndOfTree => {
                if args.verbose {
                    eprintln!("prsync: end of tree — sync complete");
                }
                Flow::Stop
            }
            Frame::BatchFileList { files } => session.batch_file_list(transport, &files)?,
            Frame::DirBatch { entries } => session.dir_batch(transport, &entries)?,
            Frame::DirEntry { path, mode, mtime } => session.dir_entry(&path, mode, mtime)?,
            Frame::TinyBatch { files } => session.tiny_batch(&files)?,
            Frame::FileManifest(info) => session.file_manifest(transport, &info)?,
            Frame::HardLink { path, link_target } => session.hard_link(&path, &link_target)?,
            Frame::Symlink { path, target } => session.symlink(&path, &target)?,
            Frame::SpecialFile {
                path,
                kind,
                mode,
                mtime,
                rdev,
            } => session.special_file(&path, kind, mode, mtime, rdev)?,
            Frame::Cancel { reason } => {
                eprintln!("prsync: transfer cancelled by peer: {reason}");
                Flow::Stop
            }
            Frame::Error { code, message } => {
                eprintln!("prsync: peer error {code}: {message}");
                Flow::Stop
            }
            other => {
                if args.verbose {
                    eprintln!("prsync: unexpected frame: {other} (ignored)");
                }
                Flow::Continue
            }
        };
        if matches!(flow, Flow::Stop) {
            break;
        }
    }

    // Directory mode/mtime go on last: every child written through a
    // directory refreshed its mtime, and a restrictive mode applied early
    // would block the children still to come.
    session.flush_dir_meta();

    // --delete: remove extraneous files from destination
    if session.args.delete
        && !session.args.dry_run
        && !session.received_paths.is_empty()
        && session.dest_root.exists()
    {
        let deleted = crate::utils::delete::delete_extraneous(
            &session.dest_root,
            &session.received_paths,
            session.args.verbose,
        );
        if session.args.verbose && deleted > 0 {
            eprintln!(
                "prsync: deleted {deleted} extraneous files from {}",
                session.dest_root.display()
            );
        }
    }
    if session.args.stats {
        eprintln!("prsync: received {} files", session.file_count);
    }
    Ok(())
}

/// A regular file the pull sender will stream in phase 2.
struct PullMeta {
    entry_path: std::path::PathBuf,
    manifest_path: String,
    size: u64,
    mtime: u64,
    mode: u32,
}

/// Pull sender — serve the daemon's root as a source tree.
///
/// Speaks the push client's phase sequence with the roles flipped:
/// `DirEntry`/`Symlink` listing → `DirBatch` (the client answers with a
/// change vector, so files it already has cost a stat and nothing
/// else) → `TinyBatch` → `BatchFileList` + chunk streams → deferred
/// `HardLink`s → `EndOfTree`.  Which metadata travels is decided by the
/// **daemon's** flags (`-l`/`-X`/`-H`…), not the client's: the operator
/// decides what leaves the machine.
///
/// # Errors
///
/// Transport, decode, or filesystem failures that leave the stream
/// unsynchronised.
pub fn handle_prsync_pull(
    transport: &mut dyn Transport,
    args: &Args,
    negotiated: Option<&crate::transfer::negotiate::NegotiatedSettings>,
) -> Result<()> {
    let root = args.effective_dest_path();
    if !root.is_dir() {
        let msg = format!("pull source {} is not a directory", root.display());
        send_error_frame(transport, 2, &msg)?;
        anyhow::bail!("{msg}");
    }

    let effective_compress = negotiated.map_or(args.compress, |s| s.compress);
    let effective_algo = negotiated
        .and_then(|s| crate::compress::CompressionAlgo::from_name(&s.compress_algo))
        .unwrap_or_else(|| {
            crate::compress::CompressionAlgo::from_name(&args.compress_choice)
                .unwrap_or(crate::compress::CompressionAlgo::Lz4)
        });
    let effective_level = negotiated.map_or(args.compress_level, |s| s.compress_level);
    let effective_chunk = negotiated.map_or(0, |s| s.chunk_target); // 0 = per-file sizing

    let mut walker = crate::scan::walker::Walker::new();
    for pat in &args.exclude {
        walker.exclude(pat);
    }
    for pat in &args.include {
        walker.include(pat);
    }
    walker.set_max_depth(usize::MAX);
    if args.one_file_system {
        walker.set_one_file_system(true);
    }
    // -D / --specials: the operator's flags decide whether device nodes
    // and FIFOs leave this machine.
    if args.should_preserve_devices() {
        walker.set_include_devices(true);
    }
    if args.should_preserve_specials() {
        walker.set_include_specials(true);
    }
    let entries = walker.walk(&root);
    if args.verbose {
        eprintln!(
            "prsync: pull: serving {} — {} entries",
            root.display(),
            entries.len()
        );
    }

    // ── Phase 1: listing frames + metadata collection ───────────
    use std::collections::HashMap;
    let mut hard_link_map: HashMap<(u64, u64), String> = HashMap::new();
    // Hard links name already-transferred files, so their frames wait
    // for phase 2 to have landed every content file.
    let mut deferred_hardlinks: Vec<Vec<u8>> = Vec::new();
    let mut file_metas: Vec<PullMeta> = Vec::new();
    let mut tiny_files: Vec<TinyEntry> = Vec::new();

    for entry in &entries {
        let manifest_path = entry.relative_path.to_string_lossy().into_owned();

        if entry.is_dir {
            let mtime = entry
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            write_frame(
                transport,
                &Frame::DirEntry {
                    path: manifest_path.clone(),
                    mode: entry.mode,
                    mtime,
                },
            )?;
            if args.verbose || args.itemize_changes {
                eprintln!("  dir     {manifest_path}");
            }
            continue;
        }

        if entry.is_symlink {
            if args.should_preserve_links() {
                let link_target = match std::fs::read_link(&entry.path) {
                    Ok(t) => t.to_string_lossy().into_owned(),
                    Err(e) => {
                        eprintln!(
                            "prsync: pull: error reading symlink {}: {e}",
                            entry.path.display()
                        );
                        continue;
                    }
                };
                write_frame(
                    transport,
                    &Frame::Symlink {
                        path: manifest_path.clone(),
                        target: link_target,
                    },
                )?;
                if args.verbose || args.itemize_changes {
                    eprintln!("  symlink   {manifest_path}");
                }
            }
            continue;
        }

        // Special file (-D): walker already gated kinds by daemon flags.
        if let Some(kind) = entry.special {
            let mtime = entry
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            write_frame(
                transport,
                &Frame::SpecialFile {
                    path: manifest_path.clone(),
                    kind: kind.to_u8(),
                    mode: entry.mode & 0o7777,
                    mtime,
                    rdev: entry.rdev,
                },
            )?;
            if args.verbose || args.itemize_changes {
                eprintln!("  special   {manifest_path} ({kind:?})");
            }
            continue;
        }

        let ino_key = (entry.dev, entry.ino);
        if args.hard_links && entry.nlink > 1 {
            if let Some(first_path) = hard_link_map.get(&ino_key) {
                deferred_hardlinks.push(encode_frame(&Frame::HardLink {
                    path: manifest_path.clone(),
                    link_target: first_path.clone(),
                })?);
                if args.verbose || args.itemize_changes {
                    eprintln!("  hardlink  {manifest_path} -> {first_path}");
                }
                continue;
            }
            hard_link_map.insert(ino_key, manifest_path.clone());
        }

        let carries_xattrs = (args.xattrs || args.acls)
            && xattr::list(&entry.path).is_ok_and(|mut names| names.next().is_some());
        if !carries_xattrs
            && entry.size > 0
            && entry.size <= crate::transfer::proto::frame::TINY_THRESHOLD
        {
            let data = match std::fs::read(&entry.path) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!(
                        "prsync: pull: error reading tiny file {}: {e}",
                        entry.path.display()
                    );
                    continue;
                }
            };
            let mtime = entry
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            tiny_files.push(TinyEntry {
                path: manifest_path,
                mode: entry.mode,
                mtime,
                data,
            });
            continue;
        }

        let mtime = entry
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        file_metas.push(PullMeta {
            entry_path: entry.path.clone(),
            manifest_path,
            size: entry.size,
            mtime,
            mode: entry.mode,
        });
    }

    // ── Phase 1b: DirBatch — the client picks what it still needs ──
    let listed: Vec<DirBatchEntry> = tiny_files
        .iter()
        .map(|te| DirBatchEntry {
            path: te.path.clone(),
            size: te.data.len() as u64,
            mtime: te.mtime,
            mode: te.mode,
        })
        .chain(file_metas.iter().map(|fm| DirBatchEntry {
            path: fm.manifest_path.clone(),
            size: fm.size,
            mtime: fm.mtime,
            mode: fm.mode,
        }))
        .collect();

    if !listed.is_empty() {
        write_frame(
            transport,
            &Frame::DirBatch {
                entries: listed.clone(),
            },
        )?;
        let resp_buf = read_frame(transport)?;
        let (resp_frame, _) = decode_frame(&resp_buf)?;
        let changed = match resp_frame {
            Frame::DirBatchResponse { changed } => changed,
            other => anyhow::bail!("expected DirBatchResponse, got: {other}"),
        };
        if changed.len() != listed.len() {
            anyhow::bail!(
                "DirBatchResponse length mismatch: {} vs {} listed",
                changed.len(),
                listed.len()
            );
        }
        if args.verbose {
            let n_changed = changed.iter().filter(|&&c| c).count();
            eprintln!("prsync: pull: {} listed, {n_changed} to send", listed.len());
        }
        let tiny_count = tiny_files.len();
        let (changed_tiny, changed_meta) = changed.split_at(tiny_count);
        tiny_files = tiny_files
            .into_iter()
            .zip(changed_tiny)
            .filter(|(_, needs)| **needs)
            .map(|(e, _)| e)
            .collect();
        file_metas = file_metas
            .into_iter()
            .zip(changed_meta)
            .filter(|(_, needs)| **needs)
            .map(|(e, _)| e)
            .collect();
    }

    // ── Phase 1c: TinyBatch, split to stay under the frame limit ──
    if !tiny_files.is_empty() {
        let max_tiny_payload = crate::transfer::proto::codec::MAX_FRAME_SIZE as usize - 4096;
        let mut offset = 0;
        while offset < tiny_files.len() {
            let mut sub_entries: Vec<TinyEntry> = Vec::new();
            let mut estimated_size: usize = 0;
            for entry in tiny_files[offset..].iter() {
                let entry_size = entry.path.len() + 20 + entry.data.len();
                if estimated_size + entry_size + 5 > max_tiny_payload {
                    break;
                }
                estimated_size += entry_size;
                sub_entries.push(entry.clone());
            }
            if sub_entries.is_empty() {
                sub_entries.push(tiny_files[offset].clone());
            }
            let sub_count = sub_entries.len();
            write_frame(transport, &Frame::TinyBatch { files: sub_entries })?;
            offset += sub_count;
        }
        tiny_files.clear();
    }

    // ── Phase 2: batched manifests + chunk streams ──────────────
    let batch_files_limit = args.batch_files;
    let batch_memory_limit = (args.batch_memory_mb as u64) * 1024 * 1024;
    let max_frame_payload = crate::transfer::proto::codec::MAX_FRAME_SIZE as u64;
    let batch_payload_limit = batch_memory_limit.min(max_frame_payload.saturating_sub(4096));

    struct BatchEntry {
        entry_path: std::path::PathBuf,
        manifest: FileInfo,
    }

    let mut total_chunks = 0usize;
    let mut missing_chunks = 0usize;
    let mut bytes_sent = 0u64;
    let mut files_sent = 0usize;
    let mut meta_offset = 0;

    while meta_offset < file_metas.len() {
        let slice_start = meta_offset;
        let mut accumulated_manifest_est: u64 = 0;
        let mut slice_end = meta_offset;
        for meta in file_metas[meta_offset..].iter() {
            let chunk_size_est = if effective_chunk > 0 {
                effective_chunk
            } else {
                256 * 1024
            };
            let est_chunks = (meta.size / chunk_size_est).max(1);
            let est_bytes = meta.manifest_path.len() as u64 + 40 + est_chunks * 28;
            if (slice_end - slice_start) >= batch_files_limit
                || accumulated_manifest_est + est_bytes > batch_payload_limit
            {
                break;
            }
            accumulated_manifest_est += est_bytes;
            slice_end += 1;
        }
        if slice_end == slice_start {
            slice_end = slice_start + 1;
        }

        let mut batch_entries: Vec<BatchEntry> = Vec::new();
        for meta in &file_metas[slice_start..slice_end] {
            let target_size = if effective_chunk > 0 {
                effective_chunk
            } else {
                args.effective_chunk_size(meta.size)
            };
            let mut manifest = match crate::transfer::proto::manifest::build_file_manifest(
                &meta.entry_path,
                target_size,
            ) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!(
                        "prsync: pull: error building manifest for {}: {e:#}",
                        meta.entry_path.display()
                    );
                    continue;
                }
            };
            manifest.path = meta.manifest_path.clone();
            if args.xattrs {
                crate::transfer::proto::manifest::fill_file_xattrs(&mut manifest, &meta.entry_path);
            }
            if args.acls {
                crate::transfer::proto::manifest::fill_file_acls(&mut manifest, &meta.entry_path);
            }
            batch_entries.push(BatchEntry {
                entry_path: meta.entry_path.clone(),
                manifest,
            });
        }

        meta_offset = slice_end;
        if batch_entries.is_empty() {
            continue;
        }

        let manifests: Vec<_> = batch_entries.iter().map(|e| e.manifest.clone()).collect();
        write_frame(transport, &Frame::BatchFileList { files: manifests })?;

        let resp_buf = read_frame(transport)?;
        let (resp_frame, _) = decode_frame(&resp_buf)?;
        let results = match resp_frame {
            Frame::BatchFileResponse { results } => results,
            other => anyhow::bail!("expected BatchFileResponse, got: {other}"),
        };
        if results.len() != batch_entries.len() {
            anyhow::bail!(
                "BatchFileResponse length mismatch: {} vs {} files",
                results.len(),
                batch_entries.len()
            );
        }

        for (be, result) in batch_entries.iter().zip(results.iter()) {
            match result {
                crate::transfer::proto::frame::BatchEntry::ChunkRequest { chunk_hashes } => {
                    match crate::transfer::sender::send_chunks(
                        transport,
                        &be.entry_path,
                        &be.manifest,
                        chunk_hashes,
                        effective_compress,
                        effective_algo,
                        effective_level,
                        None,
                    ) {
                        Ok(sent) => {
                            bytes_sent += sent;
                        }
                        Err(e) => {
                            let cancel = Frame::Cancel {
                                reason: format!("chunk error: {e:#}"),
                            };
                            send_frame_best_effort(transport, &cancel);
                            anyhow::bail!(
                                "pull: error sending chunks for {}: {e:#}",
                                be.manifest.path
                            );
                        }
                    }
                    total_chunks += be.manifest.chunks.len();
                    missing_chunks += chunk_hashes.len();
                }
                crate::transfer::proto::frame::BatchEntry::Complete { .. } => {
                    total_chunks += be.manifest.chunks.len();
                }
            }
            files_sent += 1;
        }

        // Read the Completes that follow every ChunkRequest (the client
        // queued them while we were streaming).
        for (be, result) in batch_entries.iter().zip(results.iter()) {
            if matches!(
                result,
                crate::transfer::proto::frame::BatchEntry::ChunkRequest { .. }
            ) {
                if let Err(e) = crate::transfer::sender::read_complete(transport) {
                    anyhow::bail!(
                        "pull: error reading Complete for {}: {e:#}",
                        be.manifest.path
                    );
                }
            }
        }
    }

    // ── Phase 3: deferred hard links, then EndOfTree ────────────
    if !deferred_hardlinks.is_empty() {
        for encoded in &deferred_hardlinks {
            transport.write_all(encoded)?;
        }
        transport.flush()?;
    }
    write_frame(transport, &Frame::EndOfTree)?;

    if args.verbose || args.stats {
        eprintln!(
            "prsync: pull served {files_sent} files, {missing_chunks} of {total_chunks} chunks, {} transferred",
            bytes_human(bytes_sent)
        );
    }
    Ok(())
}

/// What the daemon's frame loop should do after a handler ran.
enum Flow {
    Continue,
    Stop,
}

/// Receiver-side, per-connection state shared by the daemon's frame
/// handlers: the effective settings (negotiated values override the
/// command line) plus the bookkeeping several handlers update — the path
/// jailer and the received-path set that drives `--delete`.
struct Session<'a> {
    args: &'a Args,
    /// Confines every peer-chosen path to `dest_root` before it touches
    /// the filesystem.
    jail: crate::transfer::proto::security::PathJailer,
    dest_root: std::path::PathBuf,
    compress: bool,
    algo: crate::compress::CompressionAlgo,
    level: u8,
    file_count: usize,
    received_paths: std::collections::HashSet<std::path::PathBuf>,
    /// Directories seen this session, applied by `flush_dir_meta` once the
    /// tree is complete.
    pending_dir_meta: Vec<crate::utils::dir_meta::DirMeta>,
}

impl Session<'_> {
    /// `Frame::BatchFileList`: plan every manifest, answer with one
    /// `Frame::BatchFileResponse`, then receive the files whose entry
    /// asked for chunks.
    ///
    /// A failed receive abandons the rest of the batch but keeps the
    /// connection: chunk streams are framed per file, so the next batch
    /// header is still readable.
    fn batch_file_list(
        &mut self,
        transport: &mut dyn Transport,
        files: &[FileInfo],
    ) -> Result<Flow> {
        let args = self.args;
        // ── Batch mode: process all manifests at once ───
        let batch_count = files.len();
        let mut results = Vec::with_capacity(batch_count);
        // Destination per file, `None` where the peer's path was
        // refused.  Phase 3 walks the same indices and must skip
        // exactly the entries that were refused here.
        let mut targets: Vec<Option<std::path::PathBuf>> = Vec::with_capacity(batch_count);
        // Per-file "mtime on disk disagrees with the sender", so that
        // Phase 3 skips utimensat on the files that do not need it.
        let mut mtime_fix: Vec<bool> = Vec::with_capacity(batch_count);

        // Phase 1: plan every file, build response
        for info in files {
            let dest_path = match self.jail.resolve(&info.path) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("prsync: refusing {}: {e:#}", info.path);
                    targets.push(None);
                    mtime_fix.push(false);
                    results.push(crate::transfer::proto::frame::BatchEntry::Complete { status: 1 });
                    continue;
                }
            };
            targets.push(Some(dest_path.clone()));

            // Track received path for --delete
            self.received_paths
                .insert(info.path.trim_start_matches('/').into());

            if args.dry_run {
                if args.verbose {
                    eprintln!(
                        "prsync: would receive {} ({} chunks, {})",
                        info.path,
                        info.chunks.len(),
                        bytes_human(info.size)
                    );
                }
                // Claim-complete: the sender skips the chunk stream and
                // Phase 3 below never runs for a `None` target, so the
                // dry run neither reads chunks nor touches disk.
                targets.push(None);
                mtime_fix.push(false);
                results.push(crate::transfer::proto::frame::BatchEntry::Complete { status: 0 });
                continue;
            }

            // Compute what's needed for this file
            let plan = match crate::transfer::receiver::compute_file_plan(&dest_path, info) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("prsync: error planning receive for {}: {e:#}", info.path);
                    mtime_fix.push(false);
                    results.push(crate::transfer::proto::frame::BatchEntry::Complete { status: 1 });
                    continue;
                }
            };

            mtime_fix.push(plan.mtime_mismatch);
            if plan.all_present() {
                results.push(crate::transfer::proto::frame::BatchEntry::Complete { status: 0 });
            } else {
                results.push(crate::transfer::proto::frame::BatchEntry::ChunkRequest {
                    chunk_hashes: plan.request_hashes,
                });
            }
        }

        // Phase 2: send batch response (clone results — still needed below)
        let response = crate::transfer::proto::frame::Frame::BatchFileResponse {
            results: results.clone(),
        };
        let encoded = crate::transfer::proto::codec::encode_frame(&response)
            .context("encode BatchFileResponse")?;
        transport.write_all(&encoded)?;
        transport.flush()?;

        // Phase 3: receive files that need chunks
        for (i, info) in files.iter().enumerate() {
            let Some(dest_path) = targets[i].clone() else {
                continue; // refused in Phase 1, response already sent
            };

            // Skip already-complete files (Complete entry in response).
            let needs_chunks = match results[i] {
                crate::transfer::proto::frame::BatchEntry::ChunkRequest { .. } => true,
                crate::transfer::proto::frame::BatchEntry::Complete { .. } => false,
            };
            if !needs_chunks {
                // Create empty files that don't exist yet
                let mut created_now = false;
                if info.size == 0 && info.chunks.is_empty() && !dest_path.exists() {
                    if let Some(parent) = dest_path.parent() {
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            eprintln!("prsync: error creating parent of {}: {e}", info.path);
                        }
                    }
                    match std::fs::write(&dest_path, []) {
                        Ok(()) => {
                            created_now = true;
                            if args.verbose {
                                eprintln!("prsync: created empty file {}", info.path);
                            }
                        }
                        Err(e) => {
                            eprintln!("prsync: error creating empty file {}: {e}", info.path);
                        }
                    }
                }
                // Fix mtime so subsequent syncs can skip via mtime+size.
                // A file we just created carries the current time and
                // always needs it; one we only inspected needs it only
                // when Phase 1 found the timestamp off — which on a
                // re-sync is almost never, and skipping it removes one
                // syscall per unchanged file.
                if created_now || mtime_fix[i] {
                    crate::transfer::receiver::apply_mtime(&dest_path, info.mtime);
                }
                if created_now {
                    crate::transfer::receiver::apply_mode(&dest_path, info.mode);
                }
                continue;
            }

            if args.verbose {
                eprintln!(
                    "prsync: receiving {} ({} chunks, {})",
                    info.path,
                    info.chunks.len(),
                    bytes_human(info.size),
                );
            }

            let prog = crate::utils::progress::FileProgress::start(
                args.progress,
                &info.path,
                info.size,
                self.file_count + 1,
                0,
                args.human_readable,
            );

            if let Err(e) = crate::transfer::receiver::receive_file_from_manifest(
                transport,
                &dest_path,
                info,
                self.compress,
                self.algo,
                self.level,
                prog.as_ref(),
                true, // batch_mode — skip initial response send
            ) {
                eprintln!("prsync: error receiving {}: {e:#}", info.path);
                break;
            }
            self.file_count += 1;
        }
        // Batch complete — main loop continues to expect EndOfTree
        Ok(Flow::Continue)
    }

    /// `Frame::DirEntry`: mirror a directory from the sender.  The
    /// directory itself is created now so children can land in it; its
    /// mode and mtime are deferred to `flush_dir_meta`.
    fn dir_entry(&mut self, path: &str, mode: u32, mtime: u64) -> Result<Flow> {
        let args = self.args;
        let dest_path = match self.jail.resolve(path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing {path}: {e:#}");
                return Ok(Flow::Continue);
            }
        };

        // Track for --delete: a directory the sender kept must survive.
        self.received_paths
            .insert(path.trim_start_matches('/').into());

        if args.dry_run {
            if args.verbose || args.itemize_changes {
                eprintln!("  dir     {path}");
            }
            return Ok(Flow::Continue);
        }

        if !dest_path.is_dir() {
            if let Err(e) = std::fs::create_dir_all(&dest_path) {
                eprintln!("prsync: error creating directory {}: {e}", path);
                return Ok(Flow::Continue);
            }
            if args.verbose || args.itemize_changes {
                eprintln!("  dir     {path}");
            }
        }
        self.pending_dir_meta.push(crate::utils::dir_meta::DirMeta {
            path: dest_path,
            mode,
            mtime,
        });
        Ok(Flow::Continue)
    }

    /// Apply every directory's mode and mtime, deepest first.
    fn flush_dir_meta(&mut self) {
        crate::utils::dir_meta::flush(&mut self.pending_dir_meta, self.args.verbose);
    }

    /// `Frame::DirBatch`: compare the sender's metadata against the
    /// destination and answer with the per-entry change vector.
    fn dir_batch(
        &mut self,
        transport: &mut dyn Transport,
        entries: &[DirBatchEntry],
    ) -> Result<Flow> {
        // ── DirBatch: compare metadata, respond with change vector ──
        let mut changed = Vec::with_capacity(entries.len());
        for entry in entries {
            // A refused path is reported as unchanged: it is a path we
            // will never accept, so answering "changed" would only make
            // the peer push a payload we are about to drop.
            let Ok(dest_path) = self.jail.resolve(&entry.path) else {
                eprintln!(
                    "prsync: refusing {}: path escapes destination root",
                    entry.path
                );
                changed.push(false);
                continue;
            };

            // Every path the sender listed must survive `--delete` —
            // including entries the change vector calls unchanged, which
            // the sender then never re-sends and no later handler would
            // record.
            self.received_paths
                .insert(entry.path.trim_start_matches('/').into());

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

        let response = crate::transfer::proto::frame::Frame::DirBatchResponse { changed };
        let encoded = crate::transfer::proto::codec::encode_frame(&response)
            .context("encode DirBatchResponse")?;
        transport.write_all(&encoded)?;
        transport.flush()?;
        Ok(Flow::Continue)
    }

    /// `Frame::TinyBatch`: write every tiny file inline, then one fsync
    /// on the destination root for the whole batch.
    fn tiny_batch(&mut self, files: &[TinyEntry]) -> Result<Flow> {
        let args = self.args;
        // ── Tiny batch: write all tiny files, one fsync at end ───
        if args.verbose {
            eprintln!("prsync: processing TinyBatch with {} files", files.len());
        }

        // Track created parent directories to avoid redundant syscalls
        let mut created_dirs: std::collections::HashSet<std::path::PathBuf> =
            std::collections::HashSet::new();

        for entry in files {
            // Resolve destination path
            let Ok(dest_path) = self.jail.resolve(&entry.path) else {
                eprintln!(
                    "prsync: refusing {}: path escapes destination root",
                    entry.path
                );
                continue;
            };

            // Track for --delete
            self.received_paths
                .insert(entry.path.trim_start_matches('/').into());

            if args.dry_run {
                if args.verbose || args.itemize_changes {
                    eprintln!("  tiny    {}", entry.path);
                }
                continue;
            }

            // Check if file already has matching mtime + size
            if let Ok(meta) = dest_path.metadata() {
                let local_mtime = meta
                    .modified()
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
                    eprintln!(
                        "prsync: warning: failed to set mode for {}: {e}",
                        entry.path
                    );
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
                let ret =
                    unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
                if ret != 0 && args.verbose {
                    eprintln!(
                        "prsync: warning: failed to set mtime for {}: {}",
                        entry.path,
                        std::io::Error::last_os_error()
                    );
                }
            }

            if args.verbose || args.itemize_changes {
                eprintln!("  tiny  {}", entry.path);
            }
        }

        // Single fsync on destination root for all tiny files
        if !files.is_empty() {
            if let Ok(dir) = std::fs::File::open(&self.dest_root) {
                dir.sync_all().ok();
            }
        }
        Ok(Flow::Continue)
    }

    /// `Frame::FileManifest`: single-file push — receive the chunk stream
    /// for one manifest.  A failure ends the stream: the daemon cannot
    /// resynchronise with a mid-file peer.
    fn file_manifest(&mut self, transport: &mut dyn Transport, info: &FileInfo) -> Result<Flow> {
        let args = self.args;
        // Compute full destination path before counting the file: a
        // refused path must not reach `--delete` bookkeeping either.
        let dest_path = match self.jail.resolve(&info.path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing {}: {e:#}", info.path);
                return Ok(Flow::Continue);
            }
        };

        self.file_count += 1;

        // Track received path for --delete
        self.received_paths
            .insert(info.path.trim_start_matches('/').into());

        if args.dry_run {
            if args.verbose {
                eprintln!(
                    "prsync: would receive {} ({} chunks, {})",
                    info.path,
                    info.chunks.len(),
                    bytes_human(info.size)
                );
            }
            // Nothing on disk changed, but the sender still expects the
            // chunk-selection handshake for this manifest; claim-complete
            // so it skips sending and the stream stays aligned.
            let complete = Frame::Complete { status: 0 };
            let encoded = encode_frame(&complete)?;
            transport.write_all(&encoded)?;
            transport.flush()?;
            return Ok(Flow::Continue);
        }

        if args.verbose {
            eprintln!(
                "prsync: receiving {} ({} chunks, {})",
                info.path,
                info.chunks.len(),
                bytes_human(info.size),
            );
        }

        let prog = crate::utils::progress::FileProgress::start(
            args.progress,
            &info.path,
            info.size,
            self.file_count,
            0, // total files unknown until EndOfTree
            args.human_readable,
        );

        if let Err(e) = crate::transfer::receiver::receive_file_from_manifest(
            transport,
            &dest_path,
            info,
            self.compress,
            self.algo,
            self.level,
            prog.as_ref(),
            false,
        ) {
            eprintln!("prsync: error receiving {}: {e:#}", info.path);
            return Ok(Flow::Stop);
        }
        Ok(Flow::Continue)
    }

    /// `Frame::HardLink`: create a hard link inside the destination root.
    /// Both the link path and its target are jailled.
    fn hard_link(&mut self, path: &str, link_target: &str) -> Result<Flow> {
        let args = self.args;
        // Resolve destination path
        let dest_path = match self.jail.resolve(path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing {path}: {e:#}");
                return Ok(Flow::Continue);
            }
        };

        // The link target names an already-transferred file; without
        // jailling it a peer could hard-link any file the daemon can
        // read into the tree and pull it back on the next sync.
        let target_path = match self.jail.resolve(link_target) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing hardlink target {link_target}: {e:#}");
                return Ok(Flow::Continue);
            }
        };

        // Track for --delete
        self.received_paths
            .insert(path.trim_start_matches('/').into());

        if args.dry_run {
            if args.verbose || args.itemize_changes {
                eprintln!("  hardlink  {path} -> {link_target}");
            }
            return Ok(Flow::Continue);
        }

        // Create parent directories
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        if let Err(e) = std::fs::hard_link(&target_path, &dest_path) {
            eprintln!(
                "prsync: error hard-linking {} -> {}: {e}",
                target_path.display(),
                dest_path.display()
            );
        } else if args.verbose {
            eprintln!(
                "prsync: hardlink {} <- {}",
                dest_path.display(),
                target_path.display()
            );
        }
        Ok(Flow::Continue)
    }

    /// `Frame::Symlink`: create a symbolic link inside the destination
    /// root.  The link text itself is stored verbatim (rsync semantics).
    fn symlink(&mut self, path: &str, target: &str) -> Result<Flow> {
        let args = self.args;
        let dest_path = match self.jail.resolve(path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing {path}: {e:#}");
                return Ok(Flow::Continue);
            }
        };

        // `target` is stored verbatim as the link's content: rsync
        // preserves absolute and parent-crossing link targets, and the
        // link text alone writes nothing.  Anything later written
        // *through* it is rejected by the jailer's parent check.

        // Track for --delete
        self.received_paths
            .insert(path.trim_start_matches('/').into());

        if args.dry_run {
            if args.verbose || args.itemize_changes {
                eprintln!("  symlink   {path} -> {target}");
            }
            return Ok(Flow::Continue);
        }

        // Create parent directories
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        // Remove existing file/symlink if present
        if dest_path.exists() || dest_path.is_symlink() {
            std::fs::remove_file(&dest_path).ok();
        }

        if let Err(e) = std::os::unix::fs::symlink(target, &dest_path) {
            eprintln!(
                "prsync: error creating symlink {} -> {}: {e}",
                dest_path.display(),
                target
            );
        } else if args.verbose {
            eprintln!("prsync: symlink {} <- {}", dest_path.display(), target);
        }
        Ok(Flow::Continue)
    }

    /// `Frame::SpecialFile`: recreate a character device, block device,
    /// or FIFO inside the destination root (`-D`).  No content travels —
    /// only node type, permissions, mtime and device numbers.
    ///
    /// `mknod` requires `CAP_MKNOD`, so a permission failure is a
    /// per-file warning; the FIFO case needs no privileges at all.
    fn special_file(
        &mut self,
        path: &str,
        kind: u8,
        mode: u32,
        mtime: u64,
        rdev: u64,
    ) -> Result<Flow> {
        let args = self.args;
        let Some(kind) = SpecialKind::from_u8(kind) else {
            eprintln!("prsync: refusing {path}: unknown special file kind {kind}");
            return Ok(Flow::Continue);
        };
        let dest_path = match self.jail.resolve(path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("prsync: refusing {path}: {e:#}");
                return Ok(Flow::Continue);
            }
        };

        // Track for --delete
        self.received_paths
            .insert(path.trim_start_matches('/').into());

        if args.dry_run {
            if args.verbose || args.itemize_changes {
                eprintln!("  special   {path} ({kind:?})");
            }
            return Ok(Flow::Continue);
        }

        // Create parent directories
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        // Remove existing node/symlink if present
        if dest_path.exists() || dest_path.is_symlink() {
            std::fs::remove_file(&dest_path).ok();
        }

        match crate::compat::metadata::make_special(&dest_path, kind, mode, mtime, rdev) {
            Ok(()) => {
                if args.verbose {
                    eprintln!("prsync: special {} ({kind:?})", dest_path.display());
                }
            }
            Err(e) => eprintln!(
                "prsync: warning: special file {}: {e} (device nodes require CAP_MKNOD)",
                dest_path.display()
            ),
        }
        Ok(Flow::Continue)
    }
}

/// Send an error frame to the peer.
fn send_error_frame(transport: &mut dyn Transport, code: u32, message: &str) -> Result<()> {
    let error = Frame::Error {
        code,
        message: message.to_string(),
    };
    let encoded = encode_frame(&error)?;
    transport.write_all(&encoded)?;
    transport.flush()?;
    Ok(())
}

/// Encode and write one frame, then flush it.
///
/// The pull sender uses this for the small control frames (listing and
/// batch headers) that must reach the peer before it reacts.
fn write_frame(transport: &mut dyn Transport, frame: &Frame) -> Result<()> {
    let encoded = encode_frame(frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;
    Ok(())
}

/// Best-effort frame write used on abort paths, where the primary error
/// is already being propagated and a failed goodbye must not mask it.
fn send_frame_best_effort(transport: &mut dyn Transport, frame: &Frame) {
    if let Ok(encoded) = encode_frame(frame) {
        let _ = transport.write_all(&encoded);
        let _ = transport.flush();
    }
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

/// Read a frame body whose 5-byte header (`[length: u32 LE][tag: u8]`) has
/// already been consumed, reconstructing and decoding the full frame.
///
/// The length is re-validated before allocation so a caller that read a fresh
/// header — notably the Hello that follows a Negotiate — cannot smuggle an
/// oversized length past the frame-size guard.
fn read_frame_from_header(
    transport: &mut dyn Transport,
    header: &[u8; 5],
    label: &str,
) -> Result<Frame> {
    let frame_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let frame_len = check_frame_len(frame_len)?;
    let payload_len = frame_len.saturating_sub(1);
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        transport
            .read_exact(&mut payload)
            .with_context(|| format!("failed to read {label} frame payload"))?;
    }
    let mut full = Vec::with_capacity(5 + payload_len);
    full.extend_from_slice(header);
    full.extend_from_slice(&payload);
    let (frame, _) =
        decode_frame(&full).with_context(|| format!("failed to decode {label} frame"))?;
    Ok(frame)
}

/// Read a complete frame: 4-byte length prefix + payload.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    crate::transfer::proto::codec::read_frame(transport)
}

/// Read a frame, returning `None` on a clean EOF.
///
/// A decode or I/O failure is *not* EOF: swallowing it here made a malformed
/// frame look like the peer had politely hung up, so the daemon exited with
/// status 0 having received half a tree.  The distinction is preserved.
fn read_frame_optional(transport: &mut dyn Transport, verbose: bool) -> Option<Vec<u8>> {
    match read_frame(transport) {
        Ok(buf) => Some(buf),
        Err(e) => {
            let clean_eof = e.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::UnexpectedEof)
            });
            if clean_eof {
                if verbose {
                    eprintln!("prsync: peer closed connection");
                }
            } else {
                eprintln!("prsync: frame read failed, ending transfer: {e:#}");
            }
            None
        }
    }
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Tests
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::collections::VecDeque;
    use std::io::{ErrorKind, Read, Write};
    use std::sync::{Arc, Mutex};

    /// In-memory duplex [`Transport`]: inbound bytes are pre-loaded,
    /// everything the daemon writes is captured for inspection.
    struct BufTransport {
        inbound: Arc<Mutex<VecDeque<u8>>>,
        outbound: Arc<Mutex<Vec<u8>>>,
    }

    impl BufTransport {
        fn new(inbound: Vec<u8>) -> Self {
            Self {
                inbound: Arc::new(Mutex::new(inbound.into())),
                outbound: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn outbound(&self) -> Vec<u8> {
            self.outbound
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl Read for BufTransport {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut guard = self
                .inbound
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.is_empty() {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            let n = std::cmp::min(buf.len(), guard.len());
            let (front, back) = guard.as_mut_slices();
            let take_front = std::cmp::min(n, front.len());
            buf[..take_front].copy_from_slice(&front[..take_front]);
            if n > take_front {
                buf[take_front..n].copy_from_slice(&back[..n - take_front]);
            }
            guard.drain(..n);
            Ok(n)
        }
    }

    impl Write for BufTransport {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.outbound
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Transport for BufTransport {
        fn peer_ident(&self) -> &str {
            "test"
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }
    }

    fn client_frames(frames: &[Frame]) -> Vec<u8> {
        let mut buf = Vec::new();
        for f in frames {
            buf.extend_from_slice(&encode_frame(f).unwrap());
        }
        buf
    }

    /// Decode every whole frame in a byte buffer.
    fn drain_frames(buf: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        let mut off = 0;
        while off < buf.len() {
            let (frame, used) = decode_frame(&buf[off..]).unwrap();
            out.push(frame);
            off += used;
        }
        out
    }

    fn daemon_args(dest: &std::path::Path) -> Args {
        Args::parse_from(["prsync", "--daemon", "--dest", &dest.to_string_lossy()])
    }

    fn unix_mtime(path: &std::path::Path) -> u64 {
        std::fs::metadata(path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn unix_mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn tiny_batch_frame_writes_file_with_mode_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::TinyBatch {
                files: vec![TinyEntry {
                    path: "./a.txt".into(),
                    mode: 0o640,
                    mtime: 1_000,
                    data: b"hello".to_vec(),
                }],
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        let landed = dir.path().join("a.txt");
        assert_eq!(std::fs::read(&landed).unwrap(), b"hello");
        assert_eq!(unix_mode(&landed), 0o640);
        assert_eq!(unix_mtime(&landed), 1_000);
    }

    #[test]
    fn tiny_batch_skips_file_already_up_to_date() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let landed = dir.path().join("a.txt");
        std::fs::write(&landed, b"hello").unwrap();
        std::fs::set_permissions(&landed, std::fs::Permissions::from_mode(0o600)).unwrap();
        let times = [
            libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT,
            },
            libc::timespec {
                tv_sec: 1_000,
                tv_nsec: 0,
            },
        ];
        let cpath = std::ffi::CString::new(landed.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(
            unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) },
            0
        );

        // Same mtime and size → the write (and the mode fix) must be skipped.
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::TinyBatch {
                files: vec![TinyEntry {
                    path: "./a.txt".into(),
                    mode: 0o640,
                    mtime: 1_000,
                    data: b"hello".to_vec(),
                }],
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        assert_eq!(std::fs::read(&landed).unwrap(), b"hello");
        assert_eq!(
            unix_mode(&landed),
            0o600,
            "up-to-date file must not be rewritten"
        );
    }

    #[test]
    fn dir_entry_creates_empty_dir_with_mode_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::DirEntry {
                path: "./empty".into(),
                mode: 0o750,
                mtime: 2_000,
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        let landed = dir.path().join("empty");
        assert!(landed.is_dir());
        assert_eq!(unix_mode(&landed), 0o750);
        assert_eq!(unix_mtime(&landed), 2_000);
    }

    #[test]
    fn dir_entry_mtime_survives_children_written_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::DirEntry {
                path: "./sub".into(),
                mode: 0o750,
                mtime: 2_000,
            },
            Frame::TinyBatch {
                files: vec![TinyEntry {
                    path: "./sub/f.txt".into(),
                    mode: 0o644,
                    mtime: 3_000,
                    data: b"x".to_vec(),
                }],
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        // The child file refreshed sub's mtime on creation — the deferred
        // flush must have restored the sender's timestamp anyway.
        let sub = dir.path().join("sub");
        assert_eq!(std::fs::read(sub.join("f.txt")).unwrap(), b"x");
        assert_eq!(unix_mtime(&sub), 2_000);
        assert_eq!(unix_mode(&sub), 0o750);
    }

    #[test]
    fn nested_dir_metadata_flushes_deepest_first() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            // Parent with a mode that blocks traversal: applied last, it
            // must not have prevented the child's chmod/utimensat.
            Frame::DirEntry {
                path: "./p".into(),
                mode: 0o000,
                mtime: 1_000,
            },
            Frame::DirEntry {
                path: "./p/q".into(),
                mode: 0o700,
                mtime: 2_000,
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        let p = dir.path().join("p");
        let q = p.join("q");
        let p_mode = unix_mode(&p);
        let p_mtime = unix_mtime(&p);
        // Restore traversal (and let TempDir clean up) before stat-ing q: a
        // reader without CAP_DAC_OVERRIDE cannot walk through the 0o000
        // parent, so only root could have reached q's assertions in the
        // previous order.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        let q_mode = unix_mode(&q);
        let q_mtime = unix_mtime(&q);

        assert_eq!(q_mode, 0o700, "child dir mode");
        assert_eq!(q_mtime, 2_000, "child dir mtime");
        assert_eq!(p_mode, 0o000, "parent dir mode");
        assert_eq!(p_mtime, 1_000, "parent dir mtime");
    }

    #[test]
    fn dir_entry_outside_jail_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::DirEntry {
                path: "../evil".into(),
                mode: 0o755,
                mtime: 1,
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
        assert!(!dir.path().join("../evil").exists());
    }

    #[test]
    fn dir_batch_changes_reply_skips_traversal_and_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("same.txt"), b"payload").unwrap();
        let same_secs = std::fs::metadata(dir.path().join("same.txt"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::DirBatch {
                entries: vec![
                    // Traversal: refused, reported unchanged so the peer
                    // does not bother pushing a payload we would drop.
                    DirBatchEntry {
                        path: "../evil.txt".into(),
                        size: 1,
                        mtime: 1,
                        mode: 0o644,
                    },
                    // Matches size + mtime on disk → unchanged.
                    DirBatchEntry {
                        path: "./same.txt".into(),
                        size: 7,
                        mtime: same_secs,
                        mode: 0o644,
                    },
                    // Size differs → changed.
                    DirBatchEntry {
                        path: "./new.txt".into(),
                        size: 99,
                        mtime: same_secs,
                        mode: 0o644,
                    },
                ],
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        let replies = drain_frames(&t.outbound());
        let reply = replies
            .iter()
            .find_map(|f| match f {
                Frame::DirBatchResponse { changed } => Some(changed.clone()),
                _ => None,
            })
            .expect("DirBatchResponse");
        assert_eq!(reply, vec![false, false, true]);
        assert!(!dir.path().join("../evil.txt").exists());
        assert_eq!(
            std::fs::read(dir.path().join("same.txt")).unwrap(),
            b"payload"
        );
    }

    #[test]
    fn symlink_frame_lands_inside_jail() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("target.txt"), b"x").unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::Symlink {
                path: "./link.txt".into(),
                target: "target.txt".into(),
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
        assert!(dir.path().join("link.txt").symlink_metadata().is_ok());
    }

    #[test]
    fn special_fifo_frame_lands_inside_jail_and_bad_frames_are_survived() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::SpecialFile {
                path: "./pipe".into(),
                kind: SpecialKind::Fifo.to_u8(),
                mode: 0o640,
                mtime: 1_700_000_000,
                rdev: 0,
            },
            // Jail escape: refused, session must survive.
            Frame::SpecialFile {
                path: "../escape".into(),
                kind: SpecialKind::Fifo.to_u8(),
                mode: 0o644,
                mtime: 0,
                rdev: 0,
            },
            // Unknown kind: refused, session must survive.
            Frame::SpecialFile {
                path: "./weird".into(),
                kind: 9,
                mode: 0o644,
                mtime: 0,
                rdev: 0,
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();

        let fifo = dir.path().join("pipe");
        let md = std::fs::symlink_metadata(&fifo).expect("FIFO should be created");
        use std::os::unix::fs::FileTypeExt;
        use std::os::unix::fs::PermissionsExt;
        assert!(md.file_type().is_fifo(), "node must be a FIFO");
        assert_eq!(md.permissions().mode() & 0o7777, 0o640);
        use std::os::linux::fs::MetadataExt;
        assert_eq!(md.st_mtime(), 1_700_000_000);
        // Neither the escaped path nor the unknown-kind node may exist.
        assert!(!dir.path().join("escape").exists());
        assert!(!dir.path().join("weird").exists());
    }

    #[test]
    fn hardlink_target_outside_jail_is_refused_and_session_survives() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.txt"), b"x").unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::HardLink {
                path: "./link.txt".into(),
                link_target: "/etc/passwd".into(),
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
        // The refusal must not abort the session nor create the link.
        assert!(!dir.path().join("link.txt").exists());
    }

    #[test]
    fn first_frame_must_be_hello_or_negotiate() {
        let dir = tempfile::tempdir().unwrap();
        // Tag 0x11 (EndOfTree) is neither Hello nor Negotiate → error frame + bail.
        let in_frames = client_frames(&[Frame::EndOfTree]);
        let mut t = BufTransport::new(in_frames);
        assert!(handle_connection(&mut t, &daemon_args(dir.path())).is_err());
        let replies = drain_frames(&t.outbound());
        assert!(replies.iter().any(|f| matches!(f, Frame::Error { .. })));
    }

    #[test]
    fn negotiate_then_hello_completes_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Negotiate {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                cpu_cores: 1,
                hash_xxh128_mbps: 100.0,
                hash_blake3_mbps: 100.0,
                compress_zstd_mbps: 100.0,
                decompress_zstd_mbps: 100.0,
                compress_lz4_mbps: 100.0,
                decompress_lz4_mbps: 100.0,
                link_speed_mbps: 100.0,
            },
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec!["xattrs".into()],
            },
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
        // The daemon answers a Negotiate with its own Negotiate frame.
        let replies = drain_frames(&t.outbound());
        assert!(replies.iter().any(|f| matches!(f, Frame::Negotiate { .. })));
    }

    #[test]
    fn unknown_frame_mid_session_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let in_frames = client_frames(&[
            Frame::Hello {
                version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                capabilities: vec![],
            },
            Frame::KeepAlive,
            Frame::EndOfTree,
        ]);
        let mut t = BufTransport::new(in_frames);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
    }

    #[test]
    fn truncated_stream_is_clean_eof_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // Hello then a half-written frame header: EOF must end the
        // session gracefully (the daemon has seen no EndOfTree, but a
        // hung-up peer is not a protocol error either).
        let mut in_bytes = encode_frame(&Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec![],
        })
        .unwrap();
        in_bytes.extend_from_slice(&[0x10, 0x00, 0x00, 0x00]);
        let mut t = BufTransport::new(in_bytes);
        handle_connection(&mut t, &daemon_args(dir.path())).unwrap();
    }

    /// Transport over a connected `UnixStream`, for full-duplex loopback
    /// where both peers must answer each other's frames interactively.
    struct PipeTransport(std::os::unix::net::UnixStream);

    impl Read for PipeTransport {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for PipeTransport {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    impl Transport for PipeTransport {
        fn peer_ident(&self) -> &str {
            "pull-loopback"
        }

        fn close(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pull_hello_capability_serves_whole_tree_to_receiver_client() {
        use std::os::unix::fs::PermissionsExt;
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();

        std::fs::create_dir(src.path().join("empty")).unwrap();
        std::fs::create_dir(src.path().join("sub")).unwrap();
        std::fs::write(
            src.path().join("sub/small.txt"),
            b"pulled through the pipe\n",
        )
        .unwrap();
        std::fs::write(src.path().join("big.bin"), vec![0xa5u8; 64 * 1024]).unwrap();
        std::fs::set_permissions(
            src.path().join("big.bin"),
            std::fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        let mtime: u64 = 1_700_000_000;
        let times = [
            libc::timespec {
                tv_sec: mtime as libc::time_t,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: mtime as libc::time_t,
                tv_nsec: 0,
            },
        ];
        for rel in ["empty", "sub", "sub/small.txt", "big.bin"] {
            let c = std::ffi::CString::new(src.path().join(rel).to_string_lossy().into_owned())
                .unwrap();
            assert_eq!(
                unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) },
                0
            );
        }

        let (server_end, client_end) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut server = PipeTransport(server_end);
        let mut client = PipeTransport(client_end);
        let serve_args = daemon_args(src.path());
        // The daemon serves through the ordinary handshake, so this also
        // covers the `Hello{capabilities:["pull"]}` routing branch.
        let serve = std::thread::spawn(move || handle_connection(&mut server, &serve_args));

        client
            .write_all(
                &encode_frame(&Frame::Hello {
                    version: crate::transfer::proto::frame::PROTOCOL_VERSION,
                    capabilities: vec!["native-v1".to_string(), "pull".to_string()],
                })
                .unwrap(),
            )
            .unwrap();
        // Positional SOURCE is unused by the receive loop (the remote
        // streams whatever it likes); clap still requires it.
        let client_args = Args::parse_from([
            "prsync",
            "unused:",
            &out.path().to_string_lossy(),
            "--dest",
            &out.path().to_string_lossy(),
        ]);
        handle_prsync_files(&mut client, &client_args, None).unwrap();
        serve.join().unwrap().unwrap();

        assert!(out.path().join("empty").is_dir());
        let small = out.path().join("sub/small.txt");
        assert_eq!(std::fs::read(&small).unwrap(), b"pulled through the pipe\n");
        let big = out.path().join("big.bin");
        assert_eq!(std::fs::read(&big).unwrap(), vec![0xa5u8; 64 * 1024]);
        assert_eq!(unix_mode(&big), 0o640);
        assert_eq!(unix_mtime(&big), mtime);
        // Directory metadata survives the deepest-first meta pass.
        assert_eq!(unix_mtime(&out.path().join("sub")), mtime);
    }
}
