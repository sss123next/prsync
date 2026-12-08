//! Comprehensive benchmark suite — runs all combinations of transport,
//! compression, hashing, and parallelism, then produces a structured report.
//!
//! # Architecture
//!
//! Each benchmark creates a local loopback TCP (or TLS/QUIC) connection,
//! transfers a deterministic test file using the given configuration,
//! and measures throughput.  All combinations are enumerated and run
//! sequentially to produce a full matrix of results.
//!
//! Report is written to `bench_report.md` (append) and optionally as JSON.

pub mod profile;
pub mod report;
pub mod runner;
pub mod validation;

use std::path::Path;
use std::time::Duration;

use crate::compress::CompressionAlgo;
use crate::hash::HashAlgo;
use crate::transfer::transport::ConnType;
use serde::Serialize;

pub use report::BenchReport;
pub use runner::run_bench;

/// Run a full benchmark suite from a list of configurations.
///
/// Each config is run `runs` times (1 = single shot).  Results are
/// aggregated (mean ± stddev) in [`BenchReport`].  Optionally writes
/// Markdown and JSON reports to disk.
pub fn run_suite(configs: &[BenchConfig], runs: usize, report_path: Option<&Path>) -> BenchReport {
    let date = chrono_now();
    let commit = git_commit_hash().unwrap_or_else(|| "unknown".to_string());
    let system = system_info();

    let total = configs.len();
    let mut results = Vec::with_capacity(total);

    for (i, config) in configs.iter().enumerate() {
        let runs_label = if runs > 1 {
            format!(" ×{runs}")
        } else {
            String::new()
        };
        eprint!(
            "\r[{}/{}] {} | {} | {} | p{} | {}{} ... ",
            i + 1,
            total,
            config.transport_label(),
            config.compression_label(),
            config.hash_label(),
            config.parallel,
            bytes_human(config.file_size),
            runs_label,
        );

        let result = run_bench(config, runs);

        if let Some(ref err) = result.error {
            eprintln!("⚠️  {err}");
        } else if result.n_runs > 1 {
            eprintln!(
                "{:.1} ± {:.1} MB/s (apparent {:.1} ± {:.1} MB/s)",
                result.throughput_mbps,
                result.throughput_std_mbps,
                result.apparent_throughput_mbps,
                result.apparent_throughput_std_mbps,
            );
        } else {
            eprintln!(
                "{:.1} MB/s ({:.2} Gbps)  [wire {:.1} / apparent {:.1} MB/s]",
                result.throughput_mbps,
                result.throughput_gbps,
                result.throughput_mbps,
                result.apparent_throughput_mbps,
            );
        }

        results.push(result);
    }

    let report = BenchReport {
        date,
        commit,
        system,
        results,
    };

    if let Some(path) = report_path {
        if let Err(e) = report.write_markdown(path) {
            eprintln!("warning: failed to write Markdown report: {e}");
        }

        // Also write JSON alongside the Markdown
        let json_path = path.with_extension("json");
        if let Err(e) = report.write_json(&json_path) {
            eprintln!("warning: failed to write JSON report: {e}");
        }
    }

    report
}

/// Run predefined profiles.
pub fn run_profiles(profiles: &[profile::BenchProfile], runs: usize) -> Vec<(String, BenchReport)> {
    let mut reports = Vec::new();
    for profile in profiles {
        eprintln!(
            "\n═══════════════ Profile: {} ═══════════════",
            profile.name
        );
        eprintln!("{}", profile.description);

        let report = run_suite(&profile.configs, runs, None);

        // Show summary before moving report
        let best = report.best_configs();
        eprintln!(
            "  ✓ Best: {:.1} MB/s ({:.2} Gbps) — {} | {} | p{}",
            best.fastest.throughput_mbps,
            best.fastest.throughput_gbps,
            best.fastest.compression_label(),
            best.fastest.hash_label(),
            best.fastest.config.parallel,
        );

        reports.push((profile.name.to_string(), report));
    }
    reports
}

/// Run the comprehensive matrix (all combinations).
pub fn run_comprehensive_matrix(runs: usize) -> BenchReport {
    let configs = profile::comprehensive_matrix();
    let est_min = (configs.len() as f64 * runs as f64 * 5.0 / 60.0) as u64;
    eprintln!(
        "Running comprehensive matrix: {} configurations × {runs} runs (est. {} min)",
        configs.len(),
        est_min,
    );
    run_suite(&configs, runs, Some(Path::new("bench_report.md")))
}

// ── Helpers ─────────────────────────────────────────────────────

/// Get current date/time as string.
fn chrono_now() -> String {
    // Simple format without chrono dependency
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    // Rough format: YYYY-MM-DD HH:MM:SS
    let days = secs / 86400;
    let time_secs = secs % 86400;
    let hours = time_secs / 3600;
    let minutes = (time_secs % 3600) / 60;
    let seconds = time_secs % 60;

    // Days since Unix epoch to date (simple)
    let mut y = 1970i64;
    let mut d = days as i64;
    loop {
        let days_in_year = if is_leap(y) { 366 } else { 365 };
        if d < days_in_year {
            break;
        }
        d -= days_in_year;
        y += 1;
    }
    let months_days = if is_leap(y) {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };
    let mut m = 0usize;
    for (i, &md) in months_days.iter().enumerate() {
        if d < md {
            m = i;
            break;
        }
        d -= md;
    }

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        y,
        m + 1,
        d + 1,
        hours,
        minutes,
        seconds,
    )
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

/// Get the current git commit hash.
fn git_commit_hash() -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

/// Get system info string.
fn system_info() -> String {
    let hostname = std::process::Command::new("uname")
        .arg("-n")
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "unknown".to_string());

    let kernel = std::process::Command::new("uname")
        .args(["-r", "-m"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "unknown".to_string());

    let cpu = std::process::Command::new("sh")
        .arg("-c")
        .arg("grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ *//'")
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "unknown".to_string());

    let cpus = std::process::Command::new("sh")
        .arg("-c")
        .arg("nproc")
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "?".to_string());

    format!("{hostname} — {kernel} — {cpu} ({cpus} CPUs)")
}

/// A single benchmark configuration.
#[derive(Debug, Clone, Serialize)]
pub struct BenchConfig {
    /// Transport type.
    pub transport: ConnType,
    /// Compression algorithm and level (None = no compression).
    pub compression: Option<(CompressionAlgo, u8)>,
    /// Hash algorithm.
    pub hash: HashAlgo,
    /// Number of parallel connections.
    pub parallel: usize,
    /// Test file size in bytes.
    pub file_size: u64,
    /// Data pattern (for reproducible tests).
    pub data_pattern: DataPattern,
}

/// Data generation pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DataPattern {
    /// Deterministic PRNG (same as bench.rs).
    Deterministic,
    /// All zeroes (maximally compressible).
    Zeroes,
    /// Pseudo-random (incompressible).
    Random,
}

impl std::fmt::Display for DataPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Deterministic => write!(f, "deterministic"),
            Self::Zeroes => write!(f, "zeroes"),
            Self::Random => write!(f, "random"),
        }
    }
}

impl BenchConfig {
    /// Label for the transport type.
    pub fn transport_label(&self) -> &'static str {
        match self.transport {
            ConnType::Tcp => "TCP",
            ConnType::Tls => "TLS",
            ConnType::Quic => "QUIC",
        }
    }

    /// Label for compression.
    pub fn compression_label(&self) -> String {
        match self.compression {
            Some((algo, level)) => format!("{algo}/{level}"),
            None => "none".to_string(),
        }
    }

    /// Label for hash.
    pub fn hash_label(&self) -> &'static str {
        match self.hash {
            HashAlgo::Xxh128 => "xxh128",
            HashAlgo::Blake3 => "blake3",
        }
    }
}

/// Results from a single benchmark run.
#[derive(Debug, Clone, Serialize)]
pub struct BenchResult {
    /// Configuration that was benchmarked.
    pub config: BenchConfig,
    /// Transfer throughput in MB/s (1 MB = 1,048,576 bytes).
    /// Based on bytes actually sent on the wire (compressed when
    /// compression is enabled).
    pub throughput_mbps: f64,
    /// Transfer throughput in Gbps (wire bytes).
    pub throughput_gbps: f64,
    /// Apparent throughput in MB/s — file_size / transfer_time.
    /// Unlike `throughput_mbps`, this is independent of compression
    /// ratio and reflects the user-perceived transfer speed.
    pub apparent_throughput_mbps: f64,
    /// Apparent throughput in Gbps.
    pub apparent_throughput_gbps: f64,
    /// Wall-clock transfer time.
    pub transfer_time: Duration,
    /// Number of chunks transferred.
    pub chunks_sent: usize,
    /// Total bytes sent (may be less than file size with compression).
    pub bytes_sent: u64,
    /// How many runs this result aggregates (1 = single shot).
    pub n_runs: usize,
    /// Standard deviation of wire throughput across runs (MB/s).
    /// Zero when n_runs == 1.
    pub throughput_std_mbps: f64,
    /// Standard deviation of apparent throughput across runs (MB/s).
    pub apparent_throughput_std_mbps: f64,
    /// Any error that occurred during the run(s).
    pub error: Option<String>,
}

impl BenchResult {
    /// Label for the transport type.
    pub fn transport_label(&self) -> &'static str {
        match self.config.transport {
            ConnType::Tcp => "TCP",
            ConnType::Tls => "TLS",
            ConnType::Quic => "QUIC",
        }
    }

    /// Label for compression.
    pub fn compression_label(&self) -> String {
        match self.config.compression {
            Some((algo, level)) => format!("{algo}/{level}"),
            None => "none".to_string(),
        }
    }

    /// Label for hash.
    pub fn hash_label(&self) -> &'static str {
        match self.config.hash {
            HashAlgo::Xxh128 => "xxh128",
            HashAlgo::Blake3 => "blake3",
        }
    }
}

/// Generate deterministic test data (same PRNG as bench.rs).
pub fn generate_bench_data(size: u64, pattern: DataPattern) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    match pattern {
        DataPattern::Zeroes => {
            data.resize(size as usize, 0);
        }
        DataPattern::Deterministic | DataPattern::Random => {
            let mut state: u64 = match pattern {
                DataPattern::Deterministic => 42,
                DataPattern::Random => 123456789,
                _ => 42,
            };
            for _ in 0..size {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                data.push((state >> 40) as u8);
            }
        }
    }
    data
}

/// Format bytes in human-readable form.
pub fn bytes_human(bytes: u64) -> String {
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
