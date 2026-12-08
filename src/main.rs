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
use prsync::scan::walker::Walker;
use prsync::transfer::pipeline::sync_file;
use prsync::transfer::ssh_orchestrate::SshOrchestrator;
use prsync::utils::delete::delete_extraneous;
use prsync::utils::progress::FileProgress;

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
        if let Err(e) = prsync::daemon::run_daemon(&args) {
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

    // ── Benchmark suite ───────────────────────────────────────────
    if args.bench_suite || args.bench_profile.is_some() {
        let runs = args.bench_runs.max(1);
        if let Some(ref profile_name) = args.bench_profile {
            // Run a specific profile
            let profiles = prsync::bench_suite::profile::all_profiles();
            let profile = profiles.iter().find(|p| p.name == profile_name);
            match profile {
                Some(p) => {
                    eprintln!("Running profile: {} — {}", p.name, p.description);
                    let reports = prsync::bench_suite::run_profiles(std::slice::from_ref(p), runs);
                    eprintln!(
                        "Profile '{}' complete — {} benchmarks ({} run(s) each)",
                        profile_name,
                        reports[0].1.results.len(),
                        runs,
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
            let report = prsync::bench_suite::run_comprehensive_matrix(runs);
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
        &dest.join(source.file_name().unwrap_or(source.as_os_str()))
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
        eprintln!(
            "prsync: scanning {} — {} files",
            source.display(),
            files.len()
        );
    }

    // Determine trailing-slash semantics from the raw source argument
    let raw_source = args.source();
    let source_has_trailing_slash = raw_source.ends_with('/') || raw_source.ends_with('\\');
    // When source has no trailing slash, prepend the directory name
    let path_prefix = if !source_has_trailing_slash {
        source
            .file_name()
            .map(std::path::PathBuf::from)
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
    let mut expected_dest: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();
    // Directory mode/mtime are applied after the whole tree: writing a
    // child refreshes the parent's mtime, exactly like the remote receiver.
    let mut pending_dirs: Vec<prsync::utils::dir_meta::DirMeta> = Vec::new();

    for entry in &files {
        if entry.is_dir {
            let dest_path = dest.join(&path_prefix).join(&entry.relative_path);
            let display_rel = if !path_prefix.as_os_str().is_empty() {
                path_prefix.join(&entry.relative_path)
            } else {
                entry.relative_path.clone()
            };

            // Track for --delete: a directory the sender kept must survive,
            // empty ones included.
            expected_dest.insert(entry.relative_path.clone());

            if args.dry_run {
                if args.verbose {
                    eprintln!(
                        "prsync: DRY RUN — would create dir {}",
                        display_rel.display()
                    );
                }
            } else if !dest_path.is_dir() {
                if let Err(e) = std::fs::create_dir_all(&dest_path) {
                    eprintln!("prsync: failed to create dir {}: {e}", dest_path.display());
                    errors += 1;
                    continue;
                }
                if args.verbose || args.itemize_changes {
                    eprintln!("  dir     {}", display_rel.display());
                }
            }
            pending_dirs.push(prsync::utils::dir_meta::DirMeta {
                path: dest_path,
                mode: entry.mode,
                mtime: entry
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            });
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
                            eprintln!(
                                "prsync: error creating symlink {} -> {}: {e}",
                                dest_path.display(),
                                target.display()
                            );
                            errors += 1;
                        } else if args.verbose || args.itemize_changes {
                            eprintln!("  symlink   {}", display_rel.display());
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "prsync: error reading symlink {}: {e}",
                            entry.path.display()
                        );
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
                        eprintln!(
                            "prsync: error hard-linking {} → {}: {e}",
                            first_dest.display(),
                            dest_path.display()
                        );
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
                    hard_link_map
                        .entry(ino_key)
                        .or_insert_with(|| dest_path.clone());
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
                    let preserver =
                        prsync::compat::metadata::MetadataPreserver::from_native_args(args);
                    if let Ok(md) = preserver.collect(&entry.path) {
                        preserver.apply(&dest_path, &md).ok();
                    }
                }

                if args.verbose || args.itemize_changes {
                    let verb = if stats.missing_chunks > 0 {
                        "updated"
                    } else {
                        "up-to-date"
                    };
                    eprintln!("  {}  {}", verb, display_rel.display());
                }
            }
            Err(e) => {
                eprintln!("prsync: error syncing {}: {e:#}", entry.path.display());
                errors += 1;
            }
        }
    }

    // Directory metadata goes on last — every child copy above refreshed
    // the parent's mtime.
    if !args.dry_run {
        prsync::utils::dir_meta::flush(&mut pending_dirs, args.verbose);
    }

    // --delete: remove extraneous files from destination
    if args.delete && !args.dry_run && !expected_dest.is_empty() {
        let scan_root = dest.join(&path_prefix);
        if scan_root.exists() {
            let deleted = delete_extraneous(&scan_root, &expected_dest, args.verbose);
            if args.verbose && deleted > 0 {
                eprintln!(
                    "prsync: deleted {} extraneous files from {}",
                    deleted,
                    scan_root.display()
                );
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
                        host,
                        port,
                        fingerprint.as_deref(),
                        &quic_cfg,
                    )
                    .map_err(|e| anyhow::anyhow!("QUIC connect to {host}:{port}: {e}"))?,
                )
            }
            Some(false) => Box::new(
                prsync::transfer::transport::tls::TlsTransport::connect(
                    host,
                    port,
                    fingerprint.as_deref(),
                )
                .map_err(|e| anyhow::anyhow!("TLS connect to {host}:{port}: {e}"))?,
            ),
            None => Box::new(
                prsync::transfer::transport::tcp::TcpTransport::connect(
                    host,
                    port,
                    args.socket_buffer_size(),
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

    let transport =
        prsync::transfer::transport::ssh::SshTransport::connect(&host_full, "prsync", &remote_cmd)?;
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
                        let transport =
                            orch.connect_transport(use_tls, args.socket_buffer_size())?;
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
    if args.archive {
        cmd.arg("-a");
    }
    if args.recursive {
        cmd.arg("-r");
    }
    if args.verbose {
        cmd.arg("-v");
    }
    if args.compress {
        cmd.arg("-z");
    }
    if args.times || args.archive {
        cmd.arg("-t");
    }
    if args.delete {
        cmd.arg("--delete");
    }
    if args.progress {
        cmd.arg("-P");
    }
    if args.dry_run {
        cmd.arg("-n");
    }
    if args.human_readable {
        cmd.arg("-h");
    }
    if args.itemize_changes {
        cmd.arg("-i");
    }
    if args.stats {
        cmd.arg("--stats");
    }
    if args.one_file_system {
        cmd.arg("-x");
    }
    if args.hard_links {
        cmd.arg("-H");
    }
    if args.xattrs {
        cmd.arg("-X");
    }
    if args.links || args.archive {
        cmd.arg("-l");
    }
    if args.acls {
        cmd.arg("-A");
    }
    if args.owner || args.archive {
        cmd.arg("-o");
    }
    if args.group || args.archive {
        cmd.arg("-g");
    }
    if args.devices || args.archive {
        cmd.arg("-D");
    }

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
        match prsync::transfer::negotiate::negotiate_initiate(&mut *transport, args, &connect_addr)
        {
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
        .and_then(|s| prsync::compress::CompressionAlgo::from_name(&s.compress_algo))
        .unwrap_or_else(|| {
            prsync::compress::CompressionAlgo::from_name(&args.compress_choice)
                .unwrap_or(prsync::compress::CompressionAlgo::Lz4)
        });

    let effective_level = negotiated
        .as_ref()
        .map(|s| s.compress_level)
        .unwrap_or(args.compress_level);

    let effective_chunk = negotiated.as_ref().map(|s| s.chunk_target).unwrap_or(0u64); // 0 = use args.effective_chunk_size

    let _effective_checksum = negotiated
        .as_ref()
        .map(|s| s.hash_algo.clone())
        .unwrap_or_else(|| args.checksum.clone());

    // Send Hello
    let hello = prsync::transfer::proto::frame::Frame::Hello {
        version: 1,
        capabilities: vec!["native-v1".to_string(), "negotiate".to_string()],
    };
    let hello_encoded = prsync::transfer::proto::codec::encode_frame(&hello).expect("encode hello");
    if let Err(e) = transport
        .write_all(&hello_encoded)
        .and_then(|_| transport.flush())
    {
        eprintln!(
            "prsync: connection to {} failed: {e}",
            transport.peer_ident()
        );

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
        let src_has_trailing_slash = args.source().ends_with('/') || args.source().ends_with('\\');
        let manifest_prefix = if !src_has_trailing_slash {
            local_source
                .file_name()
                .map(std::path::PathBuf::from)
                .unwrap_or_default()
        } else {
            std::path::PathBuf::new()
        };

        use std::collections::HashMap;
        let mut hard_link_map: HashMap<(u64, u64), String> = HashMap::new();
        // Hard links cannot be created the moment their frame is produced:
        // the target's content is only written in a later phase, and the
        // receiver's `hard_link` would fail on a missing target.  Frames are
        // buffered here and flushed once every file exists.
        let mut deferred_hardlinks: Vec<Vec<u8>> = Vec::new();

        // ── Batch + Tiny file transfer ──────────────────────────
        //
        // Phase 1: send Symlink/HardLink frames inline; collect
        //          file metadata (NO manifest building yet) +
        //          read tiny file content directly.
        // Phase 2: in batches, build manifests for batch_size files,
        //          send BatchFileList, stream chunks, read Completes.
        // Phase 3: send TinyBatch (all tiny files, single fsync).
        // Phase 4: send EndOfTree.

        /// Lightweight file metadata collected before manifests are built.
        #[derive(Debug, Clone)]
        struct FileMeta {
            entry_path: std::path::PathBuf,
            manifest_path: String,
            file_size: u64,
        }

        let mut file_metas: Vec<FileMeta> = Vec::new();
        let mut tiny_files: Vec<prsync::transfer::proto::frame::TinyEntry> = Vec::new();

        // ── Phase 1: non-file frames + metadata collection ──────
        for entry in files.iter() {
            if entry.is_dir {
                // Mirror the directory itself so empty ones survive; the
                // receiver defers its mode/mtime until the tree is done.
                let manifest_path = if !manifest_prefix.as_os_str().is_empty() {
                    manifest_prefix.join(&entry.relative_path)
                } else {
                    entry.relative_path.clone()
                };
                let mtime = entry
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let dir_frame = prsync::transfer::proto::frame::Frame::DirEntry {
                    path: manifest_path.to_string_lossy().to_string(),
                    mode: entry.mode,
                    mtime,
                };
                let dir_encoded = prsync::transfer::proto::codec::encode_frame(&dir_frame)
                    .expect("encode DirEntry");
                if let Err(e) = transport
                    .write_all(&dir_encoded)
                    .and_then(|_| transport.flush())
                {
                    eprintln!("prsync: error sending DirEntry: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
                if args.verbose || args.itemize_changes {
                    eprintln!("  dir     {}", manifest_path.display());
                }
                continue;
            }

            if entry.is_symlink {
                if args.should_preserve_links() {
                    let manifest_path = if !manifest_prefix.as_os_str().is_empty() {
                        manifest_prefix.join(&entry.relative_path)
                    } else {
                        entry.relative_path.clone()
                    };
                    let manifest_path_str = manifest_path.to_string_lossy().to_string();

                    let link_target = match std::fs::read_link(&entry.path) {
                        Ok(t) => t.to_string_lossy().to_string(),
                        Err(e) => {
                            eprintln!(
                                "prsync: error reading symlink {}: {e}",
                                entry.path.display()
                            );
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

            // Hard link: defer frame, skip manifest
            let ino_key = (entry.dev, entry.ino);
            if args.hard_links && entry.nlink > 1 {
                if let Some(first_path) = hard_link_map.get(&ino_key) {
                    let hl = prsync::transfer::proto::frame::Frame::HardLink {
                        path: manifest_path_str.clone(),
                        link_target: first_path.clone(),
                    };
                    let hl_encoded =
                        prsync::transfer::proto::codec::encode_frame(&hl).expect("encode HardLink");
                    deferred_hardlinks.push(hl_encoded);
                    total_stats.total_bytes += entry.size;
                    if args.verbose || args.itemize_changes {
                        eprintln!("  hardlink  {} -> {}", manifest_path.display(), first_path);
                    }
                    continue;
                }
            }

            // ── Tiny file: read directly, skip chunked transfer ──
            //
            // TinyBatch carries only {path, mode, mtime, data}; extended
            // attributes travel in FileInfo.  A file that actually has them
            // must take the chunked path or `-X` would silently drop them.
            let carries_xattrs = (args.xattrs || args.acls)
                && xattr::list(&entry.path).is_ok_and(|mut names| names.next().is_some());
            if !carries_xattrs
                && entry.size > 0
                && entry.size <= prsync::transfer::proto::frame::TINY_THRESHOLD
            {
                let content = match std::fs::read(&entry.path) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!(
                            "prsync: error reading tiny file {}: {e}",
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

                // Record this as the link target before the path is moved, so
                // a later name for the same inode collapses into a hard link.
                if args.hard_links && entry.nlink > 1 {
                    hard_link_map
                        .entry(ino_key)
                        .or_insert_with(|| manifest_path_str.clone());
                }

                tiny_files.push(prsync::transfer::proto::frame::TinyEntry {
                    path: manifest_path_str,
                    mode: entry.mode,
                    mtime,
                    data: content,
                });
                total_stats.total_bytes += entry.size;
                if args.verbose || args.itemize_changes {
                    eprintln!("  tiny  {}", entry.relative_path.display());
                }
                continue;
            }

            // ── Regular file: store metadata (manifest built later) ─
            if args.hard_links && entry.nlink > 1 {
                hard_link_map
                    .entry(ino_key)
                    .or_insert_with(|| manifest_path_str.clone());
            }
            file_metas.push(FileMeta {
                entry_path: entry.path.clone(),
                manifest_path: manifest_path_str,
                file_size: entry.size,
            });
        }

        // ── Phase 1b: DirBatch — lightweight changed-file detection ──
        //
        // Send a metadata-only directory listing to the receiver.
        // The receiver compares mtime+size against local files and
        // responds with a boolean vector (true = changed/absent).
        // We then only build manifests (expensive!) for files that
        // actually need updating.
        let dir_entries: Vec<prsync::transfer::proto::frame::DirBatchEntry> = {
            let mut entries = Vec::with_capacity(tiny_files.len() + file_metas.len());
            for te in &tiny_files {
                entries.push(prsync::transfer::proto::frame::DirBatchEntry {
                    path: te.path.clone(),
                    size: te.data.len() as u64,
                    mtime: te.mtime,
                    mode: te.mode,
                });
            }
            for fm in &file_metas {
                // We need mtime and mode — read them from metadata.
                // This is a cheap stat(), not a manifest build.
                let meta = match std::fs::metadata(&fm.entry_path) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("prsync: stat failed for {}: {e}", fm.entry_path.display());
                        continue;
                    }
                };
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    entries.push(prsync::transfer::proto::frame::DirBatchEntry {
                        path: fm.manifest_path.clone(),
                        size: fm.file_size,
                        mtime,
                        mode: meta.permissions().mode(),
                    });
                }
                #[cfg(not(unix))]
                {
                    entries.push(prsync::transfer::proto::frame::DirBatchEntry {
                        path: fm.manifest_path.clone(),
                        size: fm.file_size,
                        mtime,
                        mode: 0o644,
                    });
                }
            }
            entries
        };

        // Send DirBatch
        let dir_frame = prsync::transfer::proto::frame::Frame::DirBatch {
            entries: dir_entries.clone(),
        };
        let dir_encoded =
            prsync::transfer::proto::codec::encode_frame(&dir_frame).expect("encode DirBatch");
        if let Err(e) = transport
            .write_all(&dir_encoded)
            .and_then(|_| transport.flush())
        {
            eprintln!("prsync: error sending DirBatch: {e:#}");
            transport.close().ok();
            return ExitCode::FAILURE;
        }

        // Read DirBatchResponse
        let resp_buf = match prsync::transfer::proto::codec::read_frame(&mut *transport) {
            Ok(buf) => buf,
            Err(e) => {
                eprintln!("prsync: error reading DirBatchResponse: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        };
        let (resp_frame, _) = match prsync::transfer::proto::codec::decode_frame(&resp_buf) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("prsync: error decoding DirBatchResponse: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        };
        let changed = match resp_frame {
            prsync::transfer::proto::frame::Frame::DirBatchResponse { changed } => changed,
            other => {
                eprintln!("prsync: expected DirBatchResponse, got: {other}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        };

        if args.verbose {
            let total = dir_entries.len();
            let n_changed = changed.iter().filter(|&&c| c).count();
            eprintln!("prsync: DirBatch: {total} entries, {n_changed} changed");
        }

        // ── Filter file_metas and tiny_files to changed only ──
        let tiny_count = tiny_files.len();
        let changed_tiny: Vec<bool> = changed[..tiny_count].to_vec();
        let changed_meta: Vec<bool> = changed[tiny_count..].to_vec();

        tiny_files = tiny_files
            .into_iter()
            .enumerate()
            .filter(|(i, _)| changed_tiny[*i])
            .map(|(_, e)| e)
            .collect();

        let original_meta_len = file_metas.len();
        file_metas = file_metas
            .into_iter()
            .enumerate()
            .filter(|(i, _)| changed_meta[*i])
            .map(|(_, e)| e)
            .collect();

        if args.verbose {
            eprintln!(
                "prsync: filtered: {} tiny files → {}, {} meta files → {}",
                tiny_count,
                tiny_files.len(),
                original_meta_len,
                file_metas.len(),
            );
        }

        // ── Phase 1c: send TinyBatch (only changed tiny files) ──
        if !tiny_files.is_empty() {
            let max_tiny_payload = prsync::transfer::proto::codec::MAX_FRAME_SIZE as usize - 4096;
            let mut tiny_offset = 0;
            while tiny_offset < tiny_files.len() {
                let mut sub_entries: Vec<prsync::transfer::proto::frame::TinyEntry> = Vec::new();
                let mut estimated_size: usize = 0;

                for entry in tiny_files[tiny_offset..].iter() {
                    let entry_size = entry.path.len() + 20 + entry.data.len();
                    let frame_overhead = 5;
                    if estimated_size + entry_size + frame_overhead > max_tiny_payload {
                        break;
                    }
                    estimated_size += entry_size;
                    sub_entries.push(entry.clone());
                }

                if sub_entries.is_empty() {
                    sub_entries.push(tiny_files[tiny_offset].clone());
                }

                let sub_count = sub_entries.len();
                let tb = prsync::transfer::proto::frame::Frame::TinyBatch { files: sub_entries };
                let encoded =
                    prsync::transfer::proto::codec::encode_frame(&tb).expect("encode TinyBatch");
                if let Err(e) = transport
                    .write_all(&encoded)
                    .and_then(|_| transport.flush())
                {
                    eprintln!("prsync: error sending TinyBatch: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }

                tiny_offset += sub_count;
            }
            // Free the tiny buffer immediately
            tiny_files.clear();
        }

        // ── Phase 2: batch protocol — build manifests on-the-fly ──
        let batch_files_limit = args.batch_files;
        let batch_memory_limit = (args.batch_memory_mb as u64) * 1024 * 1024;
        // Also cap at MAX_FRAME_SIZE minus overhead so the encoded BatchFileList
        // frame never exceeds the decoder's size limit.
        let max_frame_payload = prsync::transfer::proto::codec::MAX_FRAME_SIZE as u64;
        let batch_payload_limit = batch_memory_limit.min(max_frame_payload.saturating_sub(4096));
        let mut meta_offset = 0;

        while meta_offset < file_metas.len() {
            // Determine batch slice: bounded by file count AND estimated memory
            let slice_start = meta_offset;
            let mut accumulated_manifest_est: u64 = 0;
            let mut slice_end = meta_offset;

            for meta in file_metas[meta_offset..].iter() {
                // Estimate manifest memory:
                //   path.len() + overhead(40) + chunks * 28
                let chunk_size_est = if effective_chunk > 0 {
                    effective_chunk
                } else {
                    256 * 1024
                };
                let est_chunks = (meta.file_size / chunk_size_est).max(1);
                let est_bytes = meta.manifest_path.len() as u64 + 40 + est_chunks * 28;

                if (slice_end - slice_start) >= batch_files_limit
                    || (accumulated_manifest_est + est_bytes > batch_payload_limit)
                {
                    break;
                }
                accumulated_manifest_est += est_bytes;
                slice_end += 1;
            }

            if slice_end == slice_start {
                // Safety: should not happen; at least one file per batch
                slice_end = slice_start + 1;
            }

            let slice = &file_metas[slice_start..slice_end];

            if args.verbose {
                eprintln!(
                    "prsync: batch {}/{} — {} files, ~{} KB manifest est",
                    meta_offset / batch_files_limit.max(1) + 1,
                    (file_metas.len() + batch_files_limit - 1) / batch_files_limit.max(1),
                    slice.len(),
                    accumulated_manifest_est / 1024,
                );
            }

            // ── Build manifests for this batch ────────────────────
            struct BatchEntry {
                entry_path: std::path::PathBuf,
                manifest: prsync::transfer::proto::frame::FileInfo,
                file_size: u64,
            }

            let mut batch_entries: Vec<BatchEntry> = Vec::with_capacity(slice.len());

            for meta in slice {
                let target_size = if effective_chunk > 0 {
                    effective_chunk
                } else {
                    args.effective_chunk_size(meta.file_size)
                };

                let mut manifest = match prsync::transfer::proto::manifest::build_file_manifest(
                    &meta.entry_path,
                    target_size,
                ) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!(
                            "prsync: error building manifest for {}: {e:#}",
                            meta.entry_path.display()
                        );
                        continue;
                    }
                };
                manifest.path = meta.manifest_path.clone();

                if args.xattrs {
                    prsync::transfer::proto::manifest::fill_file_xattrs(
                        &mut manifest,
                        &meta.entry_path,
                    );
                }
                if args.acls {
                    prsync::transfer::proto::manifest::fill_file_acls(
                        &mut manifest,
                        &meta.entry_path,
                    );
                }

                batch_entries.push(BatchEntry {
                    entry_path: meta.entry_path.clone(),
                    manifest,
                    file_size: meta.file_size,
                });
            }

            if batch_entries.is_empty() {
                meta_offset = slice_end;
                continue;
            }

            // ── Send BatchFileList ───────────────────────────────
            let manifests: Vec<_> = batch_entries.iter().map(|e| e.manifest.clone()).collect();
            let batch_frame =
                prsync::transfer::proto::frame::Frame::BatchFileList { files: manifests };
            let batch_encoded = prsync::transfer::proto::codec::encode_frame(&batch_frame)
                .expect("encode BatchFileList");
            if let Err(e) = transport
                .write_all(&batch_encoded)
                .and_then(|_| transport.flush())
            {
                eprintln!("prsync: error sending BatchFileList: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }

            let resp_buf = match prsync::transfer::proto::codec::read_frame(&mut *transport) {
                Ok(buf) => buf,
                Err(e) => {
                    eprintln!("prsync: error reading BatchFileResponse: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            };
            let (resp_frame, _) = match prsync::transfer::proto::codec::decode_frame(&resp_buf) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("prsync: error decoding BatchFileResponse: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            };
            let results = match resp_frame {
                prsync::transfer::proto::frame::Frame::BatchFileResponse { results } => results,
                other => {
                    eprintln!("prsync: expected BatchFileResponse, got: {other}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            };

            // ── Send chunks for requested files ──────────────────
            for (i, result) in results.iter().enumerate() {
                let be = &batch_entries[i];
                match result {
                    prsync::transfer::proto::frame::BatchEntry::ChunkRequest { chunk_hashes } => {
                        let bytes_sent = match prsync::transfer::sender::send_chunks(
                            &mut *transport,
                            &be.entry_path,
                            &be.manifest,
                            chunk_hashes,
                            effective_compress,
                            effective_algo,
                            effective_level,
                            None,
                        ) {
                            Ok(b) => b,
                            Err(e) => {
                                eprintln!(
                                    "prsync: error sending chunks for {}: {e:#}",
                                    be.manifest.path
                                );
                                let cancel = prsync::transfer::proto::frame::Frame::Cancel {
                                    reason: format!("chunk error: {e:#}"),
                                };
                                if let Ok(encoded) =
                                    prsync::transfer::proto::codec::encode_frame(&cancel)
                                {
                                    let _ = transport.write_all(&encoded);
                                }
                                transport.close().ok();
                                return ExitCode::FAILURE;
                            }
                        };
                        total_stats.total_chunks += be.manifest.chunks.len();
                        total_stats.missing_chunks += chunk_hashes.len();
                        total_stats.bytes_sent += bytes_sent;
                        total_stats.total_bytes += be.file_size;
                    }
                    prsync::transfer::proto::frame::BatchEntry::Complete { .. } => {
                        total_stats.total_chunks += be.manifest.chunks.len();
                        total_stats.bytes_sent += 0;
                        total_stats.total_bytes += be.file_size;
                    }
                }
            }

            // ── Read all Completes (already buffered, zero RTT) ──
            for (i, result) in results.iter().enumerate() {
                if let prsync::transfer::proto::frame::BatchEntry::ChunkRequest { .. } = result {
                    if let Err(e) = prsync::transfer::sender::read_complete(&mut *transport) {
                        eprintln!(
                            "prsync: error reading Complete for {}: {e:#}",
                            batch_entries[i].manifest.path
                        );
                        transport.close().ok();
                        return ExitCode::FAILURE;
                    }
                }
            }

            // batch_entries and their manifests are dropped here
            meta_offset = slice_end;
        }

        // TinyBatch was already sent before Phase 2 (tiny_files cleared).

        // Every file the links point at now exists on the receiver, so the
        // buffered hard links can finally be created.
        if !deferred_hardlinks.is_empty() {
            for encoded in &deferred_hardlinks {
                if let Err(e) = transport.write_all(encoded) {
                    eprintln!("prsync: error writing HardLink frame: {e:#}");
                    transport.close().ok();
                    return ExitCode::FAILURE;
                }
            }
            if let Err(e) = transport.flush() {
                eprintln!("prsync: error flushing HardLink frames: {e:#}");
                transport.close().ok();
                return ExitCode::FAILURE;
            }
        }

        // Send EndOfTree
        let eot = prsync::transfer::proto::frame::Frame::EndOfTree;
        let eot_encoded = prsync::transfer::proto::codec::encode_frame(&eot).expect("encode EOT");
        if let Err(e) = transport
            .write_all(&eot_encoded)
            .and_then(|_| transport.flush())
        {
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

        let prog = FileProgress::start(
            args.progress,
            &file_name,
            file_size,
            0,
            0,
            args.human_readable,
        );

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
        let eot_encoded = prsync::transfer::proto::codec::encode_frame(&eot).expect("encode EOT");
        if let Err(e) = transport
            .write_all(&eot_encoded)
            .and_then(|_| transport.flush())
        {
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
    let first_frame = match prsync::transfer::proto::codec::decode_frame(&first_buf) {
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
            match prsync::transfer::negotiate::negotiate_respond(&mut *transport, args, &peer_addr)
            {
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
            let hello_frame = match prsync::transfer::proto::codec::decode_frame(&hello_buf) {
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
        .and_then(|s| prsync::compress::CompressionAlgo::from_name(&s.compress_algo))
        .unwrap_or_else(|| {
            prsync::compress::CompressionAlgo::from_name(&args.compress_choice)
                .unwrap_or(prsync::compress::CompressionAlgo::Lz4)
        });

    let effective_level = negotiated
        .as_ref()
        .map(|s| s.compress_level)
        .unwrap_or(args.compress_level);

    let _effective_chunk = negotiated.as_ref().map(|s| s.chunk_target).unwrap_or(0u64);

    // Create parent directory
    if let Some(parent) = local_dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }

    let mut total_stats = prsync::transfer::pipeline::SyncStats::default();
    let mut file_count = 0usize;

    // Track received paths for --delete (relative to local_dest)
    let mut received_paths: std::collections::HashSet<std::path::PathBuf> =
        std::collections::HashSet::new();

    // Receive files until EndOfTree; `None` means the connection closed.
    while let Some(frame_buf) = read_frame_optional(&mut *transport) {
        let frame = match prsync::transfer::proto::codec::decode_frame(&frame_buf) {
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
                    // Absolute path in manifest — always re-rooted under the
                    // destination, whatever the target string looked like.
                    let rel = info.path.trim_start_matches('/');
                    local_dest.join(rel)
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
                    false,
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
                            eprintln!(
                                "  hardlink  {} <- {}",
                                dest_path.display(),
                                target_path.display()
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "prsync: error hard-linking {} -> {}: {e}",
                            target_path.display(),
                            dest_path.display()
                        );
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
                        eprintln!(
                            "prsync: error creating symlink {} -> {}: {e}",
                            dest_path.display(),
                            target
                        );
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
    if args.delete && !args.dry_run && !received_paths.is_empty() && local_dest.exists() {
        let deleted = delete_extraneous(&local_dest, &received_paths, args.verbose);
        if args.verbose && deleted > 0 {
            eprintln!(
                "prsync: deleted {deleted} extraneous files from {}",
                local_dest.display()
            );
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
fn read_frame(
    transport: &mut dyn prsync::transfer::transport::Transport,
) -> anyhow::Result<Vec<u8>> {
    prsync::transfer::proto::codec::read_frame(transport)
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
fn build_native_args(
    config: &prsync::cli::rsync_args::CompatConfig,
    sources: &[String],
    dest: &str,
) -> prsync::cli::args::Args {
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
    prsync::cli::args::Args::try_parse_from(cli_args).unwrap_or_else(|e| {
        eprintln!("prsync: failed to convert rsync-compat args: {e}");
        std::process::exit(1);
    })
}
