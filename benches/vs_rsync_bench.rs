//! prsync vs rsync comparison benchmark.
//!
//! Generates test files of various sizes, runs both prsync and rsync
//! as subprocesses, and reports wall-clock time and throughput.
//!
//! Usage:
//!   cargo run --release --example vs_rsync
//!   # or as a bench:
//!   cargo bench --bench vs_rsync

use std::process::Command;
use std::time::{Duration, Instant};

/// Test scenario.
struct Scenario {
    name: &'static str,
    /// Source file size in bytes.
    src_size: u64,
    /// Fraction of source data to keep (for incremental).
    keep_fraction: f64,
    /// Whether destination pre-exists.
    incremental: bool,
}

const SCENARIOS: &[Scenario] = &[
    Scenario { name: "fresh_1MB",     src_size: 1 << 20,          keep_fraction: 1.0, incremental: false },
    Scenario { name: "fresh_100MB",   src_size: 100 << 20,        keep_fraction: 1.0, incremental: false },
    Scenario { name: "fresh_1GB",     src_size: 1 << 30,          keep_fraction: 1.0, incremental: false },
    Scenario { name: "incr_identical_1GB",  src_size: 1 << 30,    keep_fraction: 1.0, incremental: true },
    Scenario { name: "incr_5pct_100MB",     src_size: 100 << 20,  keep_fraction: 0.95, incremental: true },
];

fn main() {
    println!("═ prsync vs rsync comparison ═");
    println!("{:<25} {:>12} {:>12} {:>12} {:>12} {:>12}",
        "Scenario", "rsync(s)", "prsync(s)", "ratio", "rsync/MB/s", "prsync/MB/s");
    println!("{}", "─".repeat(90));

    for scenario in SCENARIOS {
        let dir = tempfile::tempdir().expect("tempdir");

        // Create source file
        let src = dir.path().join("source.dat");
        let src_data = generate_data(scenario.src_size);
        std::fs::write(&src, &src_data).expect("write source");

        // Pre-create destination for incremental scenarios
        let dest_rsync = dir.path().join("dest_rsync.dat");
        let dest_prsync = dir.path().join("dest_prsync.dat");

        if scenario.incremental {
            let dest_data = if scenario.keep_fraction < 1.0 {
                // Modify keep_fraction of bytes
                let mut d = src_data.clone();
                let keep_count = (d.len() as f64 * scenario.keep_fraction) as usize;
                d[keep_count..].fill(0xFF);
                d
            } else {
                src_data.clone()
            };
            std::fs::write(&dest_rsync, &dest_data).expect("write rsync dest");
            std::fs::write(&dest_prsync, &dest_data).expect("write prsync dest");
        }

        let prsync_bin = env!("CARGO_BIN_EXE_prsync");
        let dest_rsync_str = dest_rsync.to_string_lossy().to_string();
        let dest_prsync_str = dest_prsync.to_string_lossy().to_string();
        let src_str = src.to_string_lossy().to_string();

        // Warm up caches: read both files
        let _ = std::fs::read(&src).ok();

        // ── Run rsync ──────────────────────────────────────────
        let rsync_time = measure(|| {
            let output = Command::new("rsync")
                .args(["--whole-file", &src_str, &dest_rsync_str])
                .output()
                .expect("rsync execution failed");
            if !output.status.success() {
                eprintln!("rsync error: {}", String::from_utf8_lossy(&output.stderr));
            }
        });

        // ── Run prsync ─────────────────────────────────────────
        let prsync_time = measure(|| {
            let output = Command::new(&prsync_bin)
                .args([&src_str, &dest_prsync_str])
                .output()
                .expect("prsync execution failed");
            if !output.status.success() {
                eprintln!("prsync error: {}", String::from_utf8_lossy(&output.stderr));
            }
        });

        // ── Report ─────────────────────────────────────────────
        let rsync_secs = rsync_time.as_secs_f64();
        let prsync_secs = prsync_time.as_secs_f64();
        let ratio = if prsync_secs > 0.0 {
            rsync_secs / prsync_secs
        } else {
            f64::INFINITY
        };
        let rsync_mbps = if rsync_secs > 0.0 {
            scenario.src_size as f64 / rsync_secs / 1_048_576.0
        } else {
            0.0
        };
        let prsync_mbps = if prsync_secs > 0.0 {
            scenario.src_size as f64 / prsync_secs / 1_048_576.0
        } else {
            0.0
        };

        println!("{:<25} {:>8.3}s {:>8.3}s {:>7.2}× {:>9.1} {:>9.1}",
            scenario.name,
            rsync_secs, prsync_secs, ratio,
            rsync_mbps, prsync_mbps,
        );
    }
}

/// Generate test data with deterministic content.
fn generate_data(size: u64) -> Vec<u8> {
    // Use a simple LCG to generate reproducible pseudo-random data
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}

/// Measure the wall-clock time of a closure.
fn measure<F: FnOnce()>(f: F) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}
