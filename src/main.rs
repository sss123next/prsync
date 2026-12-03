//! Prsync entry point.
//!
//! Dispatches to one of three modes:
//!
//! - **Local mode**: source → dest on the same filesystem
//! - **Sender mode** (push): local source → remote dest via native protocol
//! - **Receiver mode** (pull): remote source → local dest via native protocol
//! - **Daemon mode** (`--daemon`): listen for incoming connections

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use prsync::cli::args::Args;
use prsync::cli::url::RemoteScheme;
use prsync::io::mmap_io::MappedFile;
use prsync::scan::walker::Walker;
use prsync::transfer::pipeline::sync_file;
use prsync::transfer::sender::{read_manifest_response, write_manifest_frame};
use prsync::transfer::ssh_orchestrate::SshOrchestrator;
use prsync::utils::progress::FileProgress;

mod daemon;

fn main() -> ExitCode {
    // Install rustls crypto provider for QUIC/TLS
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Collect raw args BEFORE clap parsing so we can:
    // 1. Detect --rsync-compat before clap rejects unknown flags
    // 2. Sanitize native-mode args to tolerate unsupported rsync flags
    let raw_args: Vec<String> = std::env::args().collect();

    // ── Rsync compat mode (detected before clap) ───────────────
    if raw_args.iter().any(|a| a == "--rsync-compat")
        || raw_args.iter().any(|a| a.starts_with("rsync://"))
    {
        // Strip prsync-native flags before passing to the rsync-compat parser
        let compat_args: Vec<String> = raw_args
            .iter()
            .filter(|a| *a != "--rsync-compat")
            .cloned()
            .collect();
        return run_rsync_compat(&compat_args);
    }

    // ── Native mode: tolerate unknown rsync short flags ────────
    let sanitized = prsync::cli::sanitize_argv_for_native(&raw_args);

    // ── Help pre-check: --help before clap disables required arg checks ──
    if raw_args.iter().any(|a| a == "--help") {
        use clap::CommandFactory;
        Args::command().print_help().ok();
        println!();
        return ExitCode::SUCCESS;
    }

    let args = Args::parse_from(&sanitized);

    // ── Daemon / Server mode ─────────────────────────────────────
    if args.server || args.daemon {
        if let Err(e) = daemon::run_daemon(&args) {
            eprintln!("prsync: daemon error: {e:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    // ── Network benchmark (Step 13) ───────────────────────────────
    if args.bench_server {
        if let Err(e) = prsync::bench::run_bench_server(&args) {
            eprintln!("prsync: bench-server error: {e:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if args.bench_client.is_some() {
        if let Err(e) = prsync::bench::run_bench_client(&args) {
            eprintln!("prsync: bench-client error: {e:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    // ── Benchmark suite (Phase 1) ──────────────────────────────────
    if args.bench_suite || args.bench_profile.is_some() {
        if let Some(ref profile_name) = args.bench_profile {
            // Run a specific profile
            let profiles = prsync::bench_suite::profile::all_profiles();
            let profile = profiles.iter().find(|p| p.name == profile_name);
            match profile {
                Some(p) => {
                    eprintln!("Running profile: {} — {}", p.name, p.description);
                    let reports = prsync::bench_suite::run_profiles(&[p.clone()]);
                    eprintln!(
                        "Profile '{}' complete — {} benchmarks",
                        profile_name,
                        reports[0].1.results.len(),
                    );
                }
                None => {
                    eprintln!("prsync: unknown profile '{profile_name}'");
                    eprintln!("Available profiles:");
                    for p in &profiles {
                        eprintln!("  {} — {}", p.name, p.description);
                    }
                    return ExitCode::FAILURE;
                }
            }
        } else {
            // Run comprehensive matrix
            eprintln!("prsync: running comprehensive benchmark matrix...");
            let report = prsync::bench_suite::run_comprehensive_matrix();
            let best = report.best_configs();
            eprintln!(
                "Fastest: {:.1} MB/s ({:.2} Gbps) — {} | {} | p{}",
                best.fastest.throughput_mbps,
                best.fastest.throughput_gbps,
                best.fastest.compression_label(),
                best.fastest.hash_label(),
                best.fastest.config.parallel,
            );
            eprintln!("Results appended to bench_report.md + bench_report.json");
        }
        return ExitCode::SUCCESS;
    }

    // ── Benchmark validation (Phase 4) ─────────────────────────────
    if args.bench_validate {
        eprintln!("prsync: running phase 4 validation...");
        if let Err(e) = prsync::bench_suite::validation::run_phase4(true) {
            eprintln!("prsync: validation error: {e:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    // ── Determine mode from source/dest paths ───────────────────
    let source_parsed = args.parsed_source();
    let dest_parsed = args.parsed_dest();
    let source_is_remote = source_parsed.is_some();
    let dest_is_remote = dest_parsed.is_some();

    match (source_is_remote, dest_is_remote) {
        (true, true) => {
            eprintln!("prsync: both source and dest are remote — use local path for one");
            ExitCode::FAILURE
        }
        (true, false) => {
            // Pull mode: remote source → local dest
            run_receiver(&args)
        }
        (false, true) => {
            // Push mode: local source → remote dest
            run_sender(&args)
        }
        (false, false) => {
            // Local mode: local source → local dest
            run_local(&args)
        }
    }
}

// ── Local mode ──────────────────────────────────────────────────

/// Run local file or directory sync.
fn run_local(args: &Args) -> ExitCode {
    let source = PathBuf::from(args.source());
    let dest = PathBuf::from(args.dest());

    if !source.exists() {
        eprintln!("prsync: source does not exist: {}", source.display());
        return ExitCode::FAILURE;
    }

    if source.is_dir() {
        run_local_dir(&source, &dest, args)
    } else {
        run_local_file(&source, &dest, args)
    }
}

/// Sync a single local file.
///
/// Follows rsync semantics:
/// - If `dest` is an existing directory, the source file is placed inside
///   it with its original filename.
/// - Otherwise `dest` is treated as the target file path.
fn run_local_file(source: &std::path::Path, dest: &std::path::Path, args: &Args) -> ExitCode {
    let dest = if dest.is_dir() {
        &dest.join(source.file_name().unwrap_or_else(|| source.as_os_str()))
    } else {
        dest
    };
    match sync_file(source, dest, args) {
        Ok(stats) => {
            // Preserve metadata based on active flags (-o, -g, -t, -X, -A, -D)
            if args.should_preserve_owner()
                || args.should_preserve_group()
                || args.should_preserve_times()
                || args.xattrs
                || args.acls
                || args.should_preserve_devices()
            {
                let preserver = prsync::compat::metadata::MetadataPreserver::from_native_args(args);
                if let Ok(md) = preserver.collect(source) {
                    preserver.apply(dest, &md).ok();
                }
            }
            maybe_print_stats(stats, source, args);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("prsync: error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Sync a local directory tree.
///
/// Follows rsync trailing-slash semantics:
/// - Source WITHOUT `/`: prepend source directory basename to dest path
/// - Source WITH `/`:    use relative path as-is (contents only)
fn run_local_dir(source: &std::path::Path, dest: &std::path::Path, args: &Args) -> ExitCode {
    if !dest.exists() {
        if let Err(e) = std::fs::create_dir_all(dest) {
            eprintln!("prsync: failed to create destination dir: {e}");
            return ExitCode::FAILURE;
        }
    }

    // Build walker from args
    let walker = walker_from_args(args);
    let files = walker.walk(source);

    if files.is_empty() {
        eprintln!("prsync: no files matched in {}", source.display());
        return ExitCode::SUCCESS;
    }

    if args.verbose {
        eprintln!("prsync: scanning {} — {} files", source.display(), files.len());
    }

    // Determine trailing-slash semantics from the raw source argument
    let raw_source = args.source();
    let source_has_trailing_slash = raw_source.ends_with('/') || raw_source.ends_with('\\');
    // When source has no trailing slash, prepend the directory name
    let path_prefix = if !source_has_trailing_slash {
        source
            .file_name()
            .map(|n| std::path::PathBuf::from(n))
            .unwrap_or_default()
    } else {
        std::path::PathBuf::new()
    };

    let mut total_stats = prsync::transfer::pipeline::SyncStats::default();
    let mut errors = 0usize;

    // Hard link tracking: (ino, dev) → first destination path synced
    use std::collections::HashMap;
    let mut hard_link_map: HashMap<(u64, u64), std::path::PathBuf> = HashMap::new();
    // Track expected destination paths for --delete
    let mut expected_dest: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();

    for entry in &files {
        if entry.is_dir {
            continue;
        }

        // Symlink handling
        if entry.is_symlink {
            if args.should_preserve_links() {
                let dest_path = dest.join(&path_prefix).join(&entry.relative_path);

                // Create parent directories
                if let Some(parent) = dest_path.parent() {
                    if !parent.exists() {
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            eprintln!("prsync: failed to create dir {}: {e}", parent.display());
                            errors += 1;
                            continue;
                        }
                    }
                }

                let display_rel = if !path_prefix.as_os_str().is_empty() {
                    path_prefix.join(&entry.relative_path)
                } else {
                    entry.relative_path.clone()
                };

                // Track for --delete
                expected_dest.insert(entry.relative_path.clone());

                // Read symlink target and create it
                match std::fs::read_link(&entry.path) {
                    Ok(target) => {
                        // Remove existing file/symlink if present
                        if dest_path.exists() || dest_path.is_symlink() {
                            std::fs::remove_file(&dest_path).ok();
                        }
                        if let Err(e) = std::os::unix::fs::symlink(&target, &dest_path) {
                            eprintln!("prsync: error creating symlink {} -> {}: {e}",
                                dest_path.display(), target.display());
                            errors += 1;
                        } else if args.verbose || args.itemize_changes {
                            eprintln!("  symlink   {}", display_rel.display());
                        }
                    }
                    Err(e) => {
                        eprintln!("prsync: error reading symlink {}: {e}", entry.path.display());
                        errors += 1;
                    }
                }
            }
            continue;
        }

        // Compute destination path:
        //   trailing slash:  dest / file_relative
        //   no trailing / :  dest / source_dir_name / file_relative
        let dest_path = dest.join(&path_prefix).join(&entry.relative_path);

        // Create parent directories
        if let Some(parent) = dest_path.parent() {
            if !parent.exists() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("prsync: failed to create dir {}: {e}", parent.display());
                    errors += 1;
                    continue;
                }
            }
        }

        let display_rel = if !path_prefix.as_os_str().is_empty() {
            path_prefix.join(&entry.relative_path)
        } else {
            entry.relative_path.clone()
        };

        // Track expected destination path (relative to dest) for --delete
        expected_dest.insert(entry.relative_path.clone());

        // -H: hard link detection — if we already synced this inode, hard-link instead
        let ino_key = (entry.dev, entry.ino);
        if args.hard_links && entry.nlink > 1 {
            if let Some(first_dest) = hard_link_map.get(&ino_key) {
                // Create hard link from the already-synced file
                match std::fs::hard_link(first_dest, &dest_path) {
                    Ok(()) => {
                        total_stats.total_chunks += 0;
                        total_stats.missing_chunks += 0;
                        total_stats.bytes_sent += 0;
                        total_stats.total_bytes += entry.size;

                        if args.verbose || args.itemize_changes {
                            eprintln!("  hardlink  {}", display_rel.display());
                        }
                        continue;
                    }
                    Err(e) => {
                        eprintln!("prsync: error hard-linking {} → {}: {e}",
                            first_dest.display(), dest_path.display());
                        errors += 1;
                        continue;
                    }
                }
            }
        }

        match sync_file(&entry.path, &dest_path, args) {
            Ok(stats) => {
                // Record this path for future hard links
                if args.hard_links && entry.nlink > 1 {
                    hard_link_map.entry(ino_key).or_insert_with(|| dest_path.clone());
                }

                total_stats.total_chunks += stats.total_chunks;
                total_stats.missing_chunks += stats.missing_chunks;
                total_stats.bytes_sent += stats.bytes_sent;
                total_stats.total_bytes += stats.total_bytes;

                // Preserve metadata based on active flags (-o, -g, -t, -X, -A, -D)
                if args.should_preserve_owner()
                    || args.should_preserve_group()
                    || args.should_preserve_times()
                    || args.xattrs
                    || args.acls
                    || args.should_preserve_devices()
                {
                    let preserver = prsync::compat::metadata::MetadataPreserver::from_native_args(args);
                    if let Ok(md) = preserver.collect(&entry.path) {
                        preserver.apply(&dest_path, &md).ok();
                    }
                }

                if args.verbose || args.itemize_changes {
                    let verb = if stats.missing_chunks > 0 { "updated" } else { "up-to-date" };
                    eprintln!("  {}  {}", verb, display_rel.display());
                }
            }
            Err(e) => {
                eprintln!("prsync: error syncing {}: {e:#}", entry.path.display());
                errors += 1;
            }
        }
    }

    // --delete: remove extraneous files from destination
    if args.delete && !args.dry_run && !expected_dest.is_empty() {
        let scan_root = dest.join(&path_prefix);
        if scan_root.exists() {
            let deleted = delete_extraneous(&scan_root, &expected_dest, args.verbose);
            if args.verbose && deleted > 0 {
                eprintln!("prsync: deleted {} extraneous files from {}", deleted, scan_root.display());
            }
        }
    }

    if args.verbose || args.stats {
        eprintln!(
            "prsync: {} — {} files, {} errors, {} total, {} transferred",
            source.display(),
            files.len(),
            errors,
            bytes_human(total_stats.total_bytes),
            bytes_human(total_stats.bytes_sent),
        );
    }

    if errors > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

// ── Transport resolution (native / SSH orchestration) ──────────

/// Connect via native protocol (TCP/TLS/QUIC) to a known host:port.
fn connect_native_transport(
    host: &str,
    port: u16,
    args: &Args,
) -> anyhow::Result<Box<dyn prsync::transfer::transport::Transport>> {
    let fingerprint = args
        .fingerprint
        .as_ref()
        .map(|s| hex::decode(s).unwrap_or_default());

    let transport: Box<dyn prsync::transfer::transport::Transport> =
        match args.effective_transport() {
            Some(true) => {
                let quic_cfg = prsync::transfer::transport::quic::QuicConfig::from_args(args);
                Box::new(
                    prsync::transfer::transport::quic::QuicTransport::connect(
                        host, port,
                        fingerprint.as_deref(),
                        &quic_cfg,
                    )
                    .map_err(|e| anyhow::anyhow!("QUIC connect to {host}:{port}: {e}"))?,
                )
            }
            Some(false) => Box::new(
                prsync::transfer::transport::tls::TlsTransport::connect(
                    host, port,
                    fingerprint.as_deref(),
                )
                .map_err(|e| anyhow::anyhow!("TLS connect to {host}:{port}: {e}"))?,
            ),
            None => Box::new(
                prsync::transfer::transport::tcp::TcpTransport::connect(
                    host, port, args.socket_buffer_size(),
                )
                .map_err(|e| anyhow::anyhow!("TCP connect to {host}:{port}: {e}"))?,
            ),
        };

    Ok(transport)
}

/// Connect via SSH tunnel transport (traditional rsync-over-SSH mode).
///
/// This is a compatibility fallback: runs `rsync` via SSH with equivalent
/// source/destination arguments. Used when SSH orchestration fails or
/// when `--ssh` is explicitly requested.
fn connect_ssh_tunnel_transport(
    target: &prsync::cli::url::ParsedUrl,
    args: &Args,
) -> anyhow::Result<Box<dyn prsync::transfer::transport::Transport>> {
    // Build the full host string (user@host) for SSH
    let host_full = match &target.user {
        Some(u) => format!("{u}@{}", target.host),
        None => target.host.clone(),
    };

    // Build remote command: prsync --server --daemon [--dest <path>]
    // We use --dest explicitly so clap assigns it correctly (positional
    // arg would be parsed as SOURCE instead of DEST).
    let dest = args.effective_dest();
    let remote_cmd = vec!["--server", "--daemon", "--dest", &dest];

    let transport = prsync::transfer::transport::ssh::SshTransport::connect(
        &host_full,
        "prsync",
        &remote_cmd,
    )?;
    Ok(Box::new(transport))
}

/// Resolve a remote connection for sending (push).
///
/// Returns a transport and an optional SSH orchestrator handle.
/// The orchestrator must be kept alive for the duration of the transfer.
fn resolve_sender_transport(
    target: &prsync::cli::url::ParsedUrl,
    args: &Args,
) -> anyhow::Result<(
    Box<dyn prsync::transfer::transport::Transport>,
    Option<SshOrchestrator>,
)> {
    match target.scheme {
        RemoteScheme::Prsync => {
            // Direct native protocol — no SSH at all
            let transport = connect_native_transport(&target.host, target.port, args)?;
            Ok((transport, None))
        }
        RemoteScheme::Rsync => {
            anyhow::bail!("rsync:// should be handled by compat mode");
        }
        RemoteScheme::SshOrchestrated => {
            if args.ssh {
                // Explicit --ssh flag: use SSH as transport tunnel
                let transport = connect_ssh_tunnel_transport(target, args)?;
                Ok((transport, None))
            } else {
                // Default: try SSH orchestration, fall back to SSH tunnel
                let host_full = match &target.user {
                    Some(u) => format!("{u}@{}", target.host),
                    None => target.host.clone(),
                };

                match SshOrchestrator::start(&host_full, target.port, Some(&target.path)) {
                    Ok(orch) => {
                        if args.verbose {
                            eprintln!(
                                "prsync: SSH orchestration — daemon on {}:{}",
                                orch.host(),
                                orch.port(),
                            );
                        }
                        let use_tls = args.transport_for_host(&target.host);
                        let transport = orch.connect_transport(use_tls, args.socket_buffer_size())?;
                        Ok((transport, Some(orch)))
                    }
                    Err(e) => {
                        eprintln!(
                            "prsync: SSH orchestration failed ({}), falling back to SSH tunnel",
                            e
                        );
                        let transport = connect_ssh_tunnel_transport(target, args)?;
                        Ok((transport, None))
                    }
                }
            }
        }
    }
}

/// Resolve a remote connection for receiving (pull).
///
/// Same logic as `resolve_sender_transport` but for the receiver role.
fn resolve_receiver_transport(
    target: &prsync::cli::url::ParsedUrl,
    args: &Args,
) -> anyhow::Result<(
    Box<dyn prsync::transfer::transport::Transport>,
    Option<SshOrchestrator>,
)> {
    // For receiver, the remote side is the source — we connect the same way.
    resolve_sender_transport(target, args)
}

// ── Sender mode (push to remote) ────────────────────────────────

/// Fallback: run `rsync` as a subprocess with equivalent arguments.
///
/// Used when the remote host does not have `prsync` installed but
/// `rsync` is available.  Converts prsync-native Args into rsync
/// CLI flags and spawns `rsync` directly.
fn run_rsync_fallback(args: &Args) -> ExitCode {
    let source = args.source();
    let dest = args.dest();

    if args.verbose {
        eprintln!("prsync: rsync fallback: {} → {}", source, dest);
    }

    let mut cmd = std::process::Command::new("rsync");

    // Map prsync flags to rsync flags
    if args.archive { cmd.arg("-a"); }
    if args.recursive { cmd.arg("-r"); }
    if args.verbose { cmd.arg("-v"); }
    if args.compress { cmd.arg("-z"); }
    if args.times || args.archive { cmd.arg("-t"); }
    if args.delete { cmd.arg("--delete"); }
    if args.progress { cmd.arg("-P"); }
    if args.dry_run { cmd.arg("-n"); }
    if args.human_readable { cmd.arg("-h"); }
    if args.itemize_changes { cmd.arg("-i"); }
    if args.stats { cmd.arg("--stats"); }
    if args.one_file_system { cmd.arg("-x"); }
    if args.hard_links { cmd.arg("-H"); }
    if args.xattrs { cmd.arg("-X"); }
    if args.links || args.archive { cmd.arg("-l"); }
    if args.acls { cmd.arg("-A"); }
    if args.owner || args.archive { cmd.arg("-o"); }
    if args.group || args.archive { cmd.arg("-g"); }
    if args.devices || args.archive { cmd.arg("-D"); }

    // Source and destination
    cmd.arg(source);
    cmd.arg(dest);

    if args.verbose {
        eprintln!("prsync: spawning rsync: {:?}", cmd);
    }

    match cmd.status() {
        Ok(status) => {
            if status.success() {
                ExitCode::SUCCESS
            } else {
                eprintln!("prsync: rsync exited with: {}", status);
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("prsync: failed to run rsync: {e}");
            eprintln!("prsync: install rsync or install prsync on the remote host");
            ExitCode::FAILURE
        }
    }
}


/// Run sender: push local source to remote dest.
fn run_sender(args: &Args) -> ExitCode {
    let target = match args.parsed_dest() {
        Some(t) => t,
        None => {
            eprintln!("prsync: invalid remote destination: {}", args.dest());
            return ExitCode::FAILURE;
        }
    };

    let local_source = PathBuf::from(args.source());
    if !local_source.exists() {
        eprintln!("prsync: source does not exist: {}", local_source.display());
        return ExitCode::FAILURE;
    }

    // Resolve transport with SSH orchestration or direct native
    let (mut transport, _orch) = match resolve_sender_transport(&target, args) {
        Ok((t, o)) => (t, o),
        Err(e) => {
            eprintln!("prsync: {e:#}");

            // For SSH-orchestrated targets, try rsync fallback when
            // transport resolution fails (e.g., remote binary missing
            // or incompatible).
            if target.scheme == RemoteScheme::SshOrchestrated {
                eprintln!(
                    "prsync: prsync not available on remote — falling back to rsync subprocess"
                );
                return run_rsync_fallback(args);
            }

            return ExitCode::FAILURE;
        }
    };

    // ── Auto-negotiation (when --parallel=0, skip for SSH tunnel) ──
    let mut negotiated: Option<prsync::transfer::negotiate::NegotiatedSettings> = None;
    if args.parallel == 0 && !args.ssh {
        let connect_addr = format!("{}:{}", target.host, target.port);
        match prsync::transfer::negotiate::negotiate_initiate(
            &mut *transport,
            args,
            &connect_addr,
        ) {
            Ok(settings) => {
                if args.verbose {
                    eprintln!(
                        "prsync: negotiated: parallel={} compress={} {} l{} hash={} chunk={}",
                        settings.parallel,
                        settings.compress,
                        settings.compress_algo,
                        settings.compress_level,
                        settings.hash_algo,
                        settings.chunk_target,
                    );
                }
                negotiated = Some(settings);
            }
            Err(e) => {
                eprintln!("prsync: negotiation failed (using defaults): {e:#}");
            }
        }
    } else if args.verbose {
        if args.ssh {
            eprintln!("prsync: negotiation skipped (SSH tunnel)");
        } else {
            eprintln!("prsync: negotiation skipped (--parallel={})", args.parallel);
        }
    }

    // Resolve effective settings: negotiated overrides explicit args
    let effective_compress = negotiated
        .as_ref()
        .map(|s| s.compress)
        .unwrap_or_else(|| args.effective_compress());

    let effective_algo = negotiated
        .as_ref()
        .and_then(|s| prsync::compress::CompressionAlgo::from_str(&s.compress_algo))
        .unwrap_or_else(|| {
            prsync::compress::CompressionAlgo::from_str(&args.compress_choice)
                .unwrap_or(prsync::compress::CompressionAlgo::Lz4)
        });

    let effective_level = negotiated
        .as_ref()
        .map(|s| s.compress_level)
        .unwrap_or(args.compress_level);

    let effective_chunk = negotiated
        .as_ref()
        .map(|s| s.chunk_target)
        .unwrap_or(0u64); // 0 = use args.effective_chunk_size

    let _effective_checksum = negotiated
        .as_ref()
        .map(|s| s.hash_algo.clone())
        .unwrap_or_else(|| args.checksum.clone());

    // Send Hello
    let hello = prsync::transfer::proto::frame::Frame::Hello {
        version: 1,
        capabilities: vec!["native-v1".to_string(), "negotiate".to_string()],
    };
    let hello_encoded =
        prsync::transfer::proto::codec::encode_frame(&hello).expect("encode hello");
    if let Err(e) = transport.write_all(&hello_encoded).and_then(|_| transport.flush()) {
        eprintln!("prsync: connection to {} failed: {e}", transport.peer_ident());

        // ── Fallback to rsync via SSH when prsync transport fails ──
        if target.scheme == RemoteScheme::SshOrchestrated {
            eprintln!("prsync: prsync not available on remote — falling back to rsync subprocess");
            return run_rsync_fallback(args);
        }

        return ExitCode::FAILURE;
    }

    let mut total_stats = prsync::transfer::pipeline::SyncStats::default();

    if local_source.is_dir() {
        // Directory push
        let walker = walker_from_args(args);
        let files = walker.walk(&local_source);

        if args.verbose {
            eprintln!(
                "prsync: sending directory {} — {} files",
                local_source.display(),
                files.len()
            );
        }
        if args.progress {
            eprintln!("prsync: sending {} files", files.len());
        }

        // Determine trailing-slash semantics from raw source argument
        let src_has_trailing_slash =
            args.source().ends_with('/') || args.source().ends_with('\\');
        let manifest_prefix = if !src_has_trailing_slash {
            local_source
                .file_name()
                .map(|n| std::path::PathBuf::from(n))
                .unwrap_or_default()
        } else {
            std::path::PathBuf::new()
        };

        use std::collections::HashMap;
        let mut hard_link_map: HashMap<(u64, u64), String> = HashMap::new();

        // ── Pipelined file transfer loop ─────────────────────────
        //
        // To cut per-file round trips, we pipeline: after sending
        // ChunkData for file N, we immediately send the FileManifest
        // for file N+1 *before* reading Complete(N).  This overlaps
        // the wait for Complete(N) with the receiver's processing of
        // FileManifest(N+1), so ChunkRequest(N+1) is already in the
        // TCP buffer when we finish reading Complete(N).
        //
        // State machine: `prev` holds a file whose Phase 1 (manifest
        // sent, response read) is done but Phase 2‑3 may not be
        // finished.  Each iteration finishes Phase 2‑3 for `prev`
        // while starting Phase 1 for the *current* entry, pipelining
        // the current manifest when the previous file needed chunks.
        //
        // CRITICAL: each manifest is sent exactly once.  The old code
        // sent it twice — once via send_manifest_read_request() and
        // again via a raw Frame::FileManifest encode in the pipeline
        // step — which desynced the protocol.

        struct PrevState {
            entry_path: std::path::PathBuf,
            manifest: prsync::transfer::proto::frame::FileInfo,
            outcome: prsync::transfer::sender::ManifestOutcome,
            progress: Option<FileProgress>,
            ino_key: Option<(u64, u64)>,
            rel_path: std::path::PathBuf,
            nlink: u64,
        }

        let mut prev: Option<PrevState> = None;

        for (idx, entry) in files.iter().enumerate() {
            // ── Non-file frames  ─────────────────────────────────
            if entry.is_dir {
                continue;
            }

            if entry.is_symlink {
                if args.links {
                    let manifest_path = if !manifest_prefix.as_os_str().is_empty() {
                        manifest_prefix.join(&entry.relative_path)
                    } else {
                        entry.relative_path.clone()
                    };
                    let manifest_path_str = manifest_path.to_string_lossy().to_string();

                    let link_target = match std::fs::read_link(&entry.path) {
                        Ok(t) => t.to_string_lossy().to_string(),
                        Err(e) => {
                            eprintln!("prsync: error reading symlink {}: {e}", entry.path.display());
                            continue;
                        }
                    };

                    let sym = prsync::transfer::proto::frame::Frame::Symlink {
                        path: manifest_path_str,
                        target: link_target,
                    };
                    let sym_encoded =
                        prsync::transfer::proto::codec::encode_frame(&sym).expect("encode Symlink");
                    if let Err(e) = transport.write_all(&sym_encoded) {
                        eprintln!("prsync: error writing Symlink frame: {e:#}");
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                    if let Err(e) = transport.flush() {
                        eprintln!("prsync: error flushing Symlink frame: {e:#}");
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }

                    total_stats.total_bytes += entry.size;
                    if args.verbose || args.itemize_changes {
                        eprintln!("  symlink   {}", manifest_path.display());
                    }
                }
                continue;
            }

            // Compute manifest path
            let manifest_path = if !manifest_prefix.as_os_str().is_empty() {
                manifest_prefix.join(&entry.relative_path)
            } else {
                entry.relative_path.clone()
            };
            let manifest_path_str = manifest_path.to_string_lossy().to_string();

            // Hard link: send frame, skip manifest
            let ino_key = (entry.dev, entry.ino);
            if args.hard_links && entry.nlink > 1 {
                if let Some(first_path) = hard_link_map.get(&ino_key) {
                    let hl = prsync::transfer::proto::frame::Frame::HardLink {
                        path: manifest_path_str.clone(),
                        link_target: first_path.clone(),
                    };
                    let hl_encoded =
                        prsync::transfer::proto::codec::encode_frame(&hl).expect("encode HardLink");
                    if let Err(e) = transport.write_all(&hl_encoded) {
                        eprintln!("prsync: error writing HardLink frame: {e:#}");
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                    if let Err(e) = transport.flush() {
                        eprintln!("prsync: error flushing HardLink frame: {e:#}");
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                    total_stats.total_bytes += entry.size;
                    if args.verbose || args.itemize_changes {
                        eprintln!("  hardlink  {} -> {}", manifest_path.display(), first_path);
                    }
                    continue;
                }
            }

            // ── Build manifest ──────────────────────────────────
            let target_size = if effective_chunk > 0 {
                effective_chunk
            } else {
                args.effective_chunk_size(entry.size)
            };
            let mut manifest = match prsync::transfer::proto::manifest::build_file_manifest(
                &entry.path,
                target_size,
            ) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("prsync: error building manifest for {}: {e:#}", entry.path.display());
                    continue;
                }
            };
            manifest.path = manifest_path_str;

            if args.xattrs {
                prsync::transfer::proto::manifest::fill_file_xattrs(&mut manifest, &entry.path);
            }
            if args.acls {
                prsync::transfer::proto::manifest::fill_file_acls(&mut manifest, &entry.path);
            }

            // Inline data for single-chunk uncompressed files
            let total_chunks = manifest.chunks.len();
            let inline_data = total_chunks == 1 && !effective_compress;
            if inline_data {
                let src_file: MappedFile = match MappedFile::open(&entry.path) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("prsync: error mmap for inline data: {e:#}",);
                        continue;
                    }
                };
                let src_data = src_file.as_slice();
                let chunk_len = manifest.chunks[0].length;
                let chunk_off = manifest.chunks[0].offset;
                manifest.chunks[0].data = Some(
                    src_data[chunk_off as usize..][..chunk_len as usize].to_vec(),
                );
            }

            // Per-file progress
            let prog = FileProgress::start(
                args.progress,
                &manifest.path,
                entry.size,
                idx + 1,
                files.len(),
                args.human_readable,
            );

            // ── Process previous file, pipeline current ─────────
            if let Some(p) = prev.take() {
                match p.outcome {
                    prsync::transfer::sender::ManifestOutcome::ChunksNeeded { hashes } => {
                        // Phase 2: send chunks for previous file
                        let bytes_sent = match prsync::transfer::sender::send_chunks(
                            &mut *transport,
                            &p.entry_path,
                            &p.manifest,
                            &hashes,
                            effective_compress,
                            effective_algo,
                            effective_level,
                            p.progress.as_ref(),
                        ) {
                            Ok(b) => b,
                            Err(e) => {
                                eprintln!("prsync: error sending chunks for {}: {e:#}", p.manifest.path);
                                let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                                    reason: format!("chunk error: {e:#}"),
                                };
                                if let Ok(encoded) = prsync::transfer::proto::codec::encode_frame(&cancel) {
                                    let _ = transport.write_all(&encoded);
                                }
                                transport.close().ok();
                                return ExitCode::FAILURE;
                            }
                        };

                        // Pipeline: send current manifest BEFORE reading Complete(prev)
                        if let Err(e) = write_manifest_frame(&mut *transport, &manifest) {
                            eprintln!("prsync: error sending manifest for {}: {e:#}", manifest.path);
                            let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                                reason: format!("manifest error: {e:#}"),
                            };
                            if let Ok(encoded) = prsync::transfer::proto::codec::encode_frame(&cancel) {
                                let _ = transport.write_all(&encoded);
                            }
                            transport.close().ok();
                            return ExitCode::FAILURE;
                        }

                        // Phase 3: read Complete for previous file
                        // (RTT overlaps with receiver processing current manifest)
                        if let Err(e) = prsync::transfer::sender::read_complete(&mut *transport) {
                            eprintln!("prsync: error reading Complete for {}: {e:#}", p.manifest.path);
                            transport.close().ok();
                            return ExitCode::FAILURE;
                        }

                        // Read response for current file (already buffered)
                        let outcome = match read_manifest_response(&mut *transport) {
                            Ok(o) => o,
                            Err(e) => {
                                eprintln!("prsync: error reading response for {}: {e:#}", manifest.path);
                                transport.close().ok();
                                return ExitCode::FAILURE;
                            }
                        };

                        // Record stats for previous file
                        let chunk_count = p.manifest.chunks.len();
                        total_stats.total_chunks += chunk_count;
                        total_stats.missing_chunks += hashes.len();
                        total_stats.bytes_sent += bytes_sent;
                        total_stats.total_bytes += p.manifest.size;

                        if args.hard_links && p.nlink > 1 {
                            if let Some(key) = p.ino_key {
                                hard_link_map.entry(key)
                                    .or_insert_with(|| p.rel_path.to_string_lossy().to_string());
                            }
                        }

                        if args.verbose || args.itemize_changes {
                            eprintln!(
                                "  {}  {} ({} chunks, {} missing)",
                                if hashes.is_empty() { "up-to-date" } else { "sent" },
                                p.rel_path.display(),
                                chunk_count,
                                hashes.len(),
                            );
                        }

                        // Save current as prev
                        prev = Some(PrevState {
                            entry_path: entry.path.clone(),
                            manifest,
                            outcome,
                            progress: prog,
                            ino_key: Some(ino_key),
                            rel_path: manifest_path,
                            nlink: entry.nlink,
                        });
                    }
                    prsync::transfer::sender::ManifestOutcome::AlreadyPresent => {
                        // Previous file was already present — no pipelining.
                        // Send current manifest normally and read response.
                        let chunk_count = p.manifest.chunks.len();
                        total_stats.total_chunks += chunk_count;
                        total_stats.total_bytes += p.manifest.size;

                        if args.hard_links && p.nlink > 1 {
                            if let Some(key) = p.ino_key {
                                hard_link_map.entry(key)
                                    .or_insert_with(|| p.rel_path.to_string_lossy().to_string());
                            }
                        }

                        if args.verbose || args.itemize_changes {
                            eprintln!(
                                "  up-to-date  {} ({} chunks, 0 missing)",
                                p.rel_path.display(),
                                chunk_count,
                            );
                        }

                        // Phase 1 for current file: send manifest, read response
                        let outcome = match prsync::transfer::sender::send_manifest_read_request(
                            &mut *transport,
                            &manifest,
                        ) {
                            Ok(o) => o,
                            Err(e) => {
                                eprintln!("prsync: error sending manifest for {}: {e:#}", manifest.path);
                                let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                                    reason: format!("manifest error: {e:#}"),
                                };
                                if let Ok(encoded) = prsync::transfer::proto::codec::encode_frame(&cancel) {
                                    let _ = transport.write_all(&encoded);
                                }
                                transport.close().ok();
                                return ExitCode::FAILURE;
                            }
                        };

                        prev = Some(PrevState {
                            entry_path: entry.path.clone(),
                            manifest,
                            outcome,
                            progress: prog,
                            ino_key: Some(ino_key),
                            rel_path: manifest_path,
                            nlink: entry.nlink,
                        });
                    }
                }
            } else {
                // First file: Phase 1 (send manifest, read response)
                let outcome = match prsync::transfer::sender::send_manifest_read_request(
                    &mut *transport,
                    &manifest,
                ) {
                    Ok(o) => o,
                    Err(e) => {
                        eprintln!("prsync: error sending manifest for {}: {e:#}", manifest.path);
                        let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                            reason: format!("manifest error: {e:#}"),
                        };
                        if let Ok(encoded) = prsync::transfer::proto::codec::encode_frame(&cancel) {
                            let _ = transport.write_all(&encoded);
                        }
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                };

                prev = Some(PrevState {
                    entry_path: entry.path.clone(),
                    manifest,
                    outcome,
                    progress: prog,
                    ino_key: Some(ino_key),
                    rel_path: manifest_path,
                    nlink: entry.nlink,
                });
            }
        }

        // ── Finish the last file ────────────────────────────────
        if let Some(p) = prev.take() {
            match p.outcome {
                prsync::transfer::sender::ManifestOutcome::ChunksNeeded { hashes } => {
                    let bytes_sent = match prsync::transfer::sender::send_chunks(
                        &mut *transport,
                        &p.entry_path,
                        &p.manifest,
                        &hashes,
                        effective_compress,
                        effective_algo,
                        effective_level,
                        p.progress.as_ref(),
                    ) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("prsync: error sending chunks for {}: {e:#}", p.manifest.path);
                            transport.close().ok();
                            return ExitCode::FAILURE;
                        }
                    };

                    if let Err(e) = prsync::transfer::sender::read_complete(&mut *transport) {
                        eprintln!("prsync: error reading Complete for {}: {e:#}", p.manifest.path);
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }

                    if args.hard_links && p.nlink > 1 {
                        if let Some(key) = p.ino_key {
                            hard_link_map.entry(key)
                                .or_insert_with(|| p.rel_path.to_string_lossy().to_string());
                        }
                    }

                    total_stats.total_chunks += p.manifest.chunks.len();
                    total_stats.missing_chunks += hashes.len();
                    total_stats.bytes_sent += bytes_sent;
                    total_stats.total_bytes += p.manifest.size;

                    if args.verbose || args.itemize_changes {
                        eprintln!(
                            "  sent  {} ({} chunks, {} missing)",
                            p.rel_path.display(),
                            p.manifest.chunks.len(),
                            hashes.len(),
                        );
                    }
                }
                prsync::transfer::sender::ManifestOutcome::AlreadyPresent => {
                    total_stats.total_chunks += p.manifest.chunks.len();
                    total_stats.total_bytes += p.manifest.size;
                    if args.verbose || args.itemize_changes {
                        eprintln!(
                            "  up-to-date  {} ({} chunks, 0 missing)",
                            p.rel_path.display(),
                            p.manifest.chunks.len(),
                        );
                    }
                }
            }
        }

        // Send EndOfTree
        let eot = prsync::transfer::proto::frame::Frame::EndOfTree;
        let eot_encoded =
            prsync::transfer::proto::codec::encode_frame(&eot).expect("encode EOT");
        if let Err(e) = transport.write_all(&eot_encoded).and_then(|_| transport.flush()) {
            eprintln!("prsync: failed to send EndOfTree: {e:#}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }
    } else {
        // Single file push
        let target_size = if effective_chunk > 0 {
            effective_chunk
        } else {
            args.effective_chunk_size(
                std::fs::metadata(&local_source)
                    .map(|m| m.len())
                    .unwrap_or(0),
            )
        };
        let file_size = std::fs::metadata(&local_source)
            .map(|m| m.len())
            .unwrap_or(0);
        let file_name = local_source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        // Build manifest separately so we can add xattrs
        let mut manifest = match prsync::transfer::proto::manifest::build_file_manifest(
            &local_source,
            target_size,
        ) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("prsync: error building manifest: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        };
        if args.xattrs {
            prsync::transfer::proto::manifest::fill_file_xattrs(&mut manifest, &local_source);
        }
        if args.acls {
            prsync::transfer::proto::manifest::fill_file_acls(&mut manifest, &local_source);
        }

        let prog = FileProgress::start(args.progress, &file_name, file_size, 0, 0, args.human_readable);

        match prsync::transfer::sender::send_file_with_manifest(
            &mut *transport,
            &local_source,
            target_size,
            Some(manifest),
            effective_compress,
            effective_algo,
            effective_level,
            prog.as_ref(),
        ) {
            Ok(stats) => {
                total_stats = stats;
            }
            Err(e) => {
                eprintln!("prsync: error: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        }

        // Send EndOfTree
        let eot = prsync::transfer::proto::frame::Frame::EndOfTree;
        let eot_encoded =
            prsync::transfer::proto::codec::encode_frame(&eot).expect("encode EOT");
        if let Err(e) = transport.write_all(&eot_encoded).and_then(|_| transport.flush()) {
            eprintln!("prsync: failed to send EndOfTree: {e:#}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }
    }

    if args.verbose || args.stats {
        eprintln!(
            "prsync: sent {} chunks, {} missing, {} transferred",
            total_stats.total_chunks,
            total_stats.missing_chunks,
            bytes_human(total_stats.bytes_sent),
        );
    }

    transport.close().ok();
    ExitCode::SUCCESS
}

// ── Receiver mode (pull from remote) ────────────────────────────

/// Run receiver: pull remote source to local dest.
fn run_receiver(args: &Args) -> ExitCode {
    let target = match args.parsed_source() {
        Some(t) => t,
        None => {
            eprintln!("prsync: invalid remote source: {}", args.source());
            return ExitCode::FAILURE;
        }
    };

    let local_dest = PathBuf::from(args.dest());

    // Resolve transport with SSH orchestration or direct native
    let (mut transport, _orch) = match resolve_receiver_transport(&target, args) {
        Ok((t, o)) => (t, o),
        Err(e) => {
            eprintln!("prsync: {e:#}");
            return ExitCode::FAILURE;
        }
    };

    // ── Read first frame: could be Negotiate or Hello ──────────
    let mut negotiated: Option<prsync::transfer::negotiate::NegotiatedSettings> = None;

    let first_buf = match read_frame(&mut *transport) {
        Ok(buf) => buf,
        Err(e) => {
            eprintln!("prsync: failed to read first frame: {e:#}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }
    };
    let first_frame = match
        prsync::transfer::proto::codec::decode_frame(&first_buf)
    {
        Ok((f, _)) => f,
        Err(e) => {
            eprintln!("prsync: failed to decode first frame: {e:#}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }
    };

    match &first_frame {
        prsync::transfer::proto::frame::Frame::Negotiate { .. } => {
            // Peer wants negotiation
            let peer_addr = format!("{}:{}", target.host, target.port);
            match prsync::transfer::negotiate::negotiate_respond(
                &mut *transport,
                args,
                &peer_addr,
            ) {
                Ok(settings) => {
                    if args.verbose {
                        eprintln!(
                            "prsync: negotiated: parallel={} compress={} {} l{} hash={} chunk={}",
                            settings.parallel,
                            settings.compress,
                            settings.compress_algo,
                            settings.compress_level,
                            settings.hash_algo,
                            settings.chunk_target,
                        );
                    }
                    negotiated = Some(settings);
                }
                Err(e) => {
                    eprintln!("prsync: negotiation failed (using defaults): {e:#}");
                }
            }

            // After negotiation, expect Hello
            let hello_buf = match read_frame(&mut *transport) {
                Ok(buf) => buf,
                Err(e) => {
                    eprintln!("prsync: failed to read Hello after negotiate: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            };
            let hello_frame = match
                prsync::transfer::proto::codec::decode_frame(&hello_buf)
            {
                Ok((f, _)) => f,
                Err(e) => {
                    eprintln!("prsync: failed to decode Hello frame: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            };
            if args.verbose {
                eprintln!(
                    "prsync: peer {} v{}",
                    hello_frame.name(),
                    match &hello_frame {
                        prsync::transfer::proto::frame::Frame::Hello { version, .. } => *version,
                        _ => 0,
                    }
                );
            }
        }
        prsync::transfer::proto::frame::Frame::Hello { version, .. } => {
            if args.verbose {
                eprintln!("prsync: peer Hello v{} (no negotiation)", version);
            }
        }
        other => {
            eprintln!("prsync: expected Hello or Negotiate, got: {other}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }
    }

    // Resolve effective settings: negotiated overrides explicit args
    let effective_compress = negotiated
        .as_ref()
        .map(|s| s.compress)
        .unwrap_or_else(|| args.effective_compress());

    let effective_algo = negotiated
        .as_ref()
        .and_then(|s| prsync::compress::CompressionAlgo::from_str(&s.compress_algo))
        .unwrap_or_else(|| {
            prsync::compress::CompressionAlgo::from_str(&args.compress_choice)
                .unwrap_or(prsync::compress::CompressionAlgo::Lz4)
        });

    let effective_level = negotiated
        .as_ref()
        .map(|s| s.compress_level)
        .unwrap_or(args.compress_level);

    let _effective_chunk = negotiated
        .as_ref()
        .map(|s| s.chunk_target)
        .unwrap_or(0u64);

    // Create parent directory
    if let Some(parent) = local_dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }

    let mut total_stats = prsync::transfer::pipeline::SyncStats::default();
    let mut file_count = 0usize;

    // Track received paths for --delete (relative to local_dest)
    let mut received_paths: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();

    // Receive files until EndOfTree
    loop {
        let frame_buf = match read_frame_optional(&mut *transport) {
            Some(buf) => buf,
            None => break, // connection closed
        };

        let frame = match
            prsync::transfer::proto::codec::decode_frame(&frame_buf)
        {
            Ok((f, _)) => f,
            Err(e) => {
                eprintln!("prsync: failed to decode frame: {e:#}");
                break;
            }
        };

        match frame {
            prsync::transfer::proto::frame::Frame::EndOfTree => {
                if args.verbose {
                    eprintln!("prsync: end of tree");
                }
                break;
            }
            prsync::transfer::proto::frame::Frame::FileManifest(info) => {
                file_count += 1;

                let dest_path = if info.path.starts_with('/') {
                    // Absolute path in manifest — map under dest root
                    let rel = info.path.trim_start_matches('/');
                    if target.path == "/" || target.path.is_empty() {
                        local_dest.join(rel)
                    } else {
                        local_dest.join(rel)
                    }
                } else {
                    local_dest.join(&info.path)
                };

                // Track received path for --delete
                received_paths.insert(info.path.trim_start_matches('/').into());

                if args.verbose {
                    eprintln!(
                        "prsync: receiving {} ({} chunks, {})",
                        info.path,
                        info.chunks.len(),
                        bytes_human(info.size),
                    );
                }

                let prog = FileProgress::start(
                    args.progress,
                    &info.path,
                    info.size,
                    file_count,
                    0, // total files unknown until EndOfTree
                    args.human_readable,
                );

                match prsync::transfer::receiver::receive_file_from_manifest(
                    &mut *transport,
                    &dest_path,
                    &info,
                    effective_compress,
                    effective_algo,
                    effective_level,
                    prog.as_ref(),
                ) {
                    Ok(stats) => {
                        total_stats.total_chunks += stats.total_chunks;
                        total_stats.missing_chunks += stats.missing_chunks;
                        total_stats.bytes_sent += stats.bytes_sent;
                        total_stats.total_bytes += stats.total_bytes;
                    }
                    Err(e) => {
                        eprintln!("prsync: error receiving {}: {e:#}", info.path);
                        // Send Cancel to inform the peer that transfer is aborted
                        let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                            reason: format!("receive error: {e:#}"),
                        };
                        if let Ok(encoded) = prsync::transfer::proto::codec::encode_frame(&cancel) {
                            let _ = transport.write_all(&encoded);
                        }
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                }
            }
            prsync::transfer::proto::frame::Frame::HardLink { path, link_target } => {
                file_count += 1;

                // Track for --delete (relative path)
                received_paths.insert(path.trim_start_matches('/').into());

                let dest_path = if path.starts_with('/') {
                    let rel = path.trim_start_matches('/');
                    local_dest.join(rel)
                } else {
                    local_dest.join(&path)
                };

                // Resolve the target path (also relative to dest root)
                let target_path = if link_target.starts_with('/') {
                    let rel = link_target.trim_start_matches('/');
                    local_dest.join(rel)
                } else {
                    local_dest.join(&link_target)
                };

                // Create parent directories
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent).ok();
                }

                match std::fs::hard_link(&target_path, &dest_path) {
                    Ok(()) => {
                        if args.verbose || args.itemize_changes {
                            eprintln!("  hardlink  {} <- {}", dest_path.display(), target_path.display());
                        }
                    }
                    Err(e) => {
                        eprintln!("prsync: error hard-linking {} -> {}: {e}",
                            target_path.display(), dest_path.display());
                    }
                }
            }
            prsync::transfer::proto::frame::Frame::Symlink { path, target } => {
                file_count += 1;

                let dest_path = if path.starts_with('/') {
                    let rel = path.trim_start_matches('/');
                    local_dest.join(rel)
                } else {
                    local_dest.join(&path)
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

                match std::os::unix::fs::symlink(&target, &dest_path) {
                    Ok(()) => {
                        if args.verbose || args.itemize_changes {
                            eprintln!("  symlink   {} -> {}", dest_path.display(), target);
                        }
                    }
                    Err(e) => {
                        eprintln!("prsync: error creating symlink {} -> {}: {e}",
                            dest_path.display(), target);
                    }
                }
            }
            prsync::transfer::proto::frame::Frame::Cancel { reason } => {
                eprintln!("prsync: transfer cancelled by peer: {reason}");
                break;
            }
            other => {
                if args.verbose {
                    eprintln!("prsync: unexpected frame: {other}");
                }
            }
        }
    }

    // --delete: remove extraneous files from destination
    if args.delete && !args.dry_run && !received_paths.is_empty() {
        if local_dest.exists() {
            let deleted = delete_extraneous(&local_dest, &received_paths, args.verbose);
            if args.verbose && deleted > 0 {
                eprintln!("prsync: deleted {deleted} extraneous files from {}", local_dest.display());
            }
        }
    }

    if args.verbose || args.stats {
        eprintln!(
            "prsync: received {} chunks, {} missing, {} transferred",
            total_stats.total_chunks,
            total_stats.missing_chunks,
            bytes_human(total_stats.bytes_sent),
        );
    }

    transport.close().ok();
    ExitCode::SUCCESS
}

// ── Helpers ─────────────────────────────────────────────────────

/// Build a `Walker` from CLI args.
fn walker_from_args(args: &Args) -> Walker {
    let mut walker = Walker::new();

    // Apply --exclude and --include patterns
    for pat in &args.exclude {
        walker.exclude(pat);
    }
    for pat in &args.include {
        walker.include(pat);
    }

    if args.archive || args.recursive {
        walker.set_max_depth(usize::MAX);
    }

    // -x: one file system
    if args.one_file_system {
        walker.set_one_file_system(true);
    }

    walker
}

/// Print sync stats if requested.
fn maybe_print_stats(
    stats: prsync::transfer::pipeline::SyncStats,
    source: &std::path::Path,
    args: &Args,
) {
    if args.verbose || args.stats {
        let verb = if args.dry_run {
            "would transfer"
        } else {
            "transferred"
        };
        eprintln!(
            "prsync: {} — {} chunks total, {} chunks missing, {} {}",
            source.display(),
            stats.total_chunks,
            stats.missing_chunks,
            bytes_human(stats.bytes_sent),
            verb,
        );
    }
}

/// Read a complete frame from a transport (4-byte length prefix + payload).
fn read_frame(transport: &mut dyn prsync::transfer::transport::Transport) -> anyhow::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .map_err(|e| anyhow::anyhow!("failed to read frame length: {e}"))?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut frame_buf[4..])
        .map_err(|e| anyhow::anyhow!("failed to read frame payload: {e}"))?;
    Ok(frame_buf)
}

/// Read a frame, returning `None` on connection close (EOF).
fn read_frame_optional(
    transport: &mut dyn prsync::transfer::transport::Transport,
) -> Option<Vec<u8>> {
    read_frame(transport).ok()
}

/// Format bytes in human-readable form.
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

/// Delete files in `root` that are not in `keep`.
///
/// Walks `root` recursively and removes files (and empty directories)
/// whose paths (relative to `root`) are absent from `keep`.
/// Returns the number of deleted files.
pub(crate) fn delete_extraneous(root: &std::path::Path, keep: &std::collections::HashSet<std::path::PathBuf>, verbose: bool) -> usize {
    let mut count = 0usize;
    if !root.exists() {
        return 0;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);

        if path.is_dir() {
            // Recurse, then try to remove empty dirs
            count += delete_extraneous(&path, keep, verbose);
            if path.read_dir().map_or(false, |mut d| d.next().is_none()) {
                std::fs::remove_dir(&path).ok();
                if verbose {
                    eprintln!("  deleting   {}", rel.display());
                }
            }
        } else if !keep.contains(&path) && !keep.contains(rel) {
            // Try matching both full path and relative path
            if std::fs::remove_file(&path).is_ok() {
                count += 1;
                if verbose {
                    eprintln!("  deleting   {}", rel.display());
                }
            }
        }
    }
    count
}

// ── Rsync-compat mode ──────────────────────────────────────────

/// Run in `--rsync-compat` mode: parse args as rsync and dispatch.
fn run_rsync_compat(raw_args: &[String]) -> ExitCode {
    // Parse arguments as rsync-compatible
    let config = match prsync::cli::compat::RsyncCompatParser::parse(raw_args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("prsync: --rsync-compat parse error: {e}");
            return ExitCode::FAILURE;
        }
    };

    if config.verbose {
        eprintln!("prsync: rsync-compat mode — parsed config:");
        eprintln!("  sources:    {:?}", config.sources);
        eprintln!("  dest:       {:?}", config.destination);
        eprintln!("  remote:     {}", config.dest_is_remote);
        eprintln!("  archive:    {}", config.archive);
        eprintln!("  verbose:    {}", config.verbose);
        eprintln!("  compress:   {}", config.compress);
        eprintln!("  recursive:  {}", config.recursive);
        eprintln!("  delete:     {}", config.delete);
        eprintln!("  dry-run:    {}", config.dry_run);
        if !config.exclude.is_empty() {
            eprintln!("  exclude:    {:?}", config.exclude);
        }
        if !config.include.is_empty() {
            eprintln!("  include:    {:?}", config.include);
        }
    }

    let sources = config.sources.clone();
    let dest = match &config.destination {
        Some(d) => d.clone(),
        None => {
            eprintln!("prsync: no destination specified");
            return ExitCode::FAILURE;
        }
    };

    if sources.is_empty() {
        eprintln!("prsync: no source files specified");
        return ExitCode::FAILURE;
    }

    // Build Args struct from parsed config for the rest of the pipeline
    let native_args = build_native_args(&config, &sources, &dest);

    if config.dry_run {
        eprintln!("prsync: dry-run — would transfer:");
        for src in &sources {
            eprintln!("  {}", src);
        }
        eprintln!("  → {}", dest);
        return ExitCode::SUCCESS;
    }

    // Dispatch to the same native modes
    let source_is_remote = prsync::cli::args::is_remote_path(native_args.source());
    let dest_is_remote = prsync::cli::args::is_remote_path(native_args.dest());

    match (source_is_remote, dest_is_remote) {
        (true, true) => {
            eprintln!("prsync: both source and dest are remote");
            ExitCode::FAILURE
        }
        (true, false) => run_receiver(&native_args),
        (false, true) => run_sender(&native_args),
        (false, false) => run_local(&native_args),
    }
}

/// Build a native Args from a parsed CompatConfig.
fn build_native_args(config: &prsync::cli::rsync_args::CompatConfig, sources: &[String], dest: &str) -> prsync::cli::args::Args {
    use clap::Parser;

    // Build clap-style args from the parsed config
    let mut cli_args = vec!["prsync".to_string()];

    // Map rsync flags to prsync flags
    if config.archive {
        cli_args.push("--archive".to_string());
    }
    if config.verbose {
        cli_args.push("--verbose".to_string());
    }
    if config.recursive {
        cli_args.push("--recursive".to_string());
    }
    if config.times {
        cli_args.push("--times".to_string());
    }
    if config.sparse {
        cli_args.push("--sparse".to_string());
    }
    if config.dry_run {
        cli_args.push("--dry-run".to_string());
    }
    if config.checksum {
        cli_args.push("--checksum-skip".to_string());
    }
    if config.human_readable {
        cli_args.push("--human-readable".to_string());
    }
    if config.itemize_changes {
        cli_args.push("--itemize-changes".to_string());
    }
    if config.stats {
        cli_args.push("--stats".to_string());
    }
    if config.progress {
        cli_args.push("--progress".to_string());
    }
    if config.delete {
        cli_args.push("--delete".to_string());
    }
    if config.quiet {
        cli_args.push("--quiet".to_string());
    }

    // Add source and destination
    if sources.len() > 1 {
        // For now, just use the first source for native mode
        // Multi-source in rsync-compat would need directory-level sync
        cli_args.push(sources[0].clone());
    } else if !sources.is_empty() {
        cli_args.push(sources[0].clone());
    }
    cli_args.push(dest.to_string());

    // Parse as native Args
    prsync::cli::args::Args::try_parse_from(cli_args)
        .unwrap_or_else(|e| {
            eprintln!("prsync: failed to convert rsync-compat args: {e}");
            std::process::exit(1);
        })
}
