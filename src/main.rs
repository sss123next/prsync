use std::process::ExitCode;

use clap::Parser;

use prsync::cli::args::Args;
use prsync::transfer::pipeline::sync_file;

fn main() -> ExitCode {
    let args = Args::parse();

    // Future: dispatch to --rsync-compat mode
    if args.rsync_compat {
        eprintln!("prsync: --rsync-compat mode not yet implemented");
        return ExitCode::FAILURE;
    }

    // Resolve source and dest paths
    let source = &args.source;
    let dest = &args.dest;

    if !source.exists() {
        eprintln!("prsync: source does not exist: {}", source.display());
        return ExitCode::FAILURE;
    }

    if source.is_dir() {
        eprintln!("prsync: directory syncing not yet implemented (use --rsync-compat for now)");
        return ExitCode::FAILURE;
    }

    // Single file sync
    match sync_file(source, dest, &args) {
        Ok(stats) => {
            if args.verbose || args.stats {
                let verb = if args.dry_run { "would transfer" } else { "transferred" };
                eprintln!(
                    "prsync: {} — {} chunks total, {} chunks missing, {} {}",
                    source.display(),
                    stats.total_chunks,
                    stats.missing_chunks,
                    bytes_human(stats.bytes_sent),
                    verb,
                );
                if stats.total_bytes > 0 {
                    let pct = stats.bytes_sent as f64 / stats.total_bytes as f64 * 100.0;
                    eprintln!(
                        "prsync: efficiency — {:.1}% of file transferred ({}/{})",
                        pct,
                        bytes_human(stats.bytes_sent),
                        bytes_human(stats.total_bytes),
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("prsync: error: {:#}", e);
            ExitCode::FAILURE
        }
    }
}

/// Format bytes in human-readable form (duplicated from pipeline.rs
/// for main.rs standalone use — will be unified in utils).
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
