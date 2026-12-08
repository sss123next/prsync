//! prsync vs rsync comparison benchmark.
//!
//! Generates test files of various sizes, runs both prsync and rsync
//! as subprocesses, and reports wall-clock time and throughput.
//!
//! Scenarios:
//!   A-D: Fresh copy at various sizes (1 MB, 100 MB, 1 GB, 10 GB*)
//!   E-H: Incremental at various change levels (0%, 1%, 5%, 25%, 50%)
//!   I:    10k small files directory sync (Scenario D from plan)
//!   J:    Delta efficiency sweep (multiple change levels)
//!
//! * 10 GB scenario requires VS_RSYNC_LARGE=1 env var (opting in).
//!
//! Usage:
//!   cargo bench --bench vs_rsync
//!   VS_RSYNC_LARGE=1 cargo bench --bench vs_rsync   # includes 10 GB
//!   cargo run --release --example vs_rsync

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

// ── Constants ───────────────────────────────────────────────────

/// Block of "small file" size for the directory scenario.
const SMALL_FILE_SIZE: u64 = 4 * 1024; // 4 KiB
const FILES_PER_DIR: usize = 100;
const NUM_DIRS: usize = 100;
const TOTAL_SMALL_FILES: usize = FILES_PER_DIR * NUM_DIRS; // 10 000

// ── Single-file scenarios ──────────────────────────────────────

struct Scenario {
    name: &'static str,
    src_size: u64,
    /// Fraction of source that remains unchanged in the destination.
    keep_fraction: f64,
    incremental: bool,
}

const SCENARIOS: &[Scenario] = &[
    // Fresh copy
    Scenario {
        name: "fresh_1MB",
        src_size: 1 << 20,
        keep_fraction: 1.0,
        incremental: false,
    },
    Scenario {
        name: "fresh_100MB",
        src_size: 100 << 20,
        keep_fraction: 1.0,
        incremental: false,
    },
    Scenario {
        name: "fresh_1GB",
        src_size: 1 << 30,
        keep_fraction: 1.0,
        incremental: false,
    },
    // Incremental — identical
    Scenario {
        name: "incr_identical_1GB",
        src_size: 1 << 30,
        keep_fraction: 1.0,
        incremental: true,
    },
    // Incremental — various change levels on 100 MB
    Scenario {
        name: "incr_0pct_100MB",
        src_size: 100 << 20,
        keep_fraction: 1.0,
        incremental: true,
    },
    Scenario {
        name: "incr_1pct_100MB",
        src_size: 100 << 20,
        keep_fraction: 0.99,
        incremental: true,
    },
    Scenario {
        name: "incr_5pct_100MB",
        src_size: 100 << 20,
        keep_fraction: 0.95,
        incremental: true,
    },
    Scenario {
        name: "incr_25pct_100MB",
        src_size: 100 << 20,
        keep_fraction: 0.75,
        incremental: true,
    },
    Scenario {
        name: "incr_50pct_100MB",
        src_size: 100 << 20,
        keep_fraction: 0.50,
        incremental: true,
    },
];

/// Fresh-copy 10 GB scenario (behind env gate).
const LARGE_SCENARIO: Scenario = Scenario {
    name: "fresh_10GB",
    src_size: 10u64 << 30, // 10 GiB
    keep_fraction: 1.0,
    incremental: false,
};

// ── Main ────────────────────────────────────────────────────────

fn main() {
    let include_large = std::env::var("VS_RSYNC_LARGE").is_ok();

    if include_large {
        println!("═ prsync vs rsync comparison (LARGE mode — 10 GB included) ═");
    } else {
        println!("═ prsync vs rsync comparison ═");
        println!("  Set VS_RSYNC_LARGE=1 to include 10 GB scenario");
    }
    println!();

    run_single_file_scenarios(include_large);
    println!();
    run_directory_scenario();
    println!();
    run_delta_efficiency();
}

// ── Single-file scenarios ───────────────────────────────────────

fn run_single_file_scenarios(include_large: bool) {
    println!("── Single-file scenarios ──────────────────────────────");
    println!(
        "{:<25} {:>12} {:>12} {:>12} {:>12} {:>12}",
        "Scenario", "rsync(s)", "prsync(s)", "ratio", "rsync/MB/s", "prsync/MB/s"
    );
    println!("{}", "─".repeat(90));

    for scenario in SCENARIOS {
        run_one_scenario(scenario);
    }

    if include_large {
        run_one_scenario(&LARGE_SCENARIO);
    }
}

fn run_one_scenario(scenario: &Scenario) {
    let dir = tempfile::tempdir().expect("tempdir");

    // Create source file
    let src = dir.path().join("source.dat");
    eprint!("  Generating {} ... ", bytes_human(scenario.src_size));
    let src_data = generate_data(scenario.src_size);
    std::fs::write(&src, &src_data).expect("write source");
    eprintln!("done");

    // Pre-create destination for incremental scenarios
    let dest_rsync = dir.path().join("dest_rsync.dat");
    let dest_prsync = dir.path().join("dest_prsync.dat");

    if scenario.incremental {
        let dest_data = if scenario.keep_fraction < 1.0 {
            let keep_bytes = (scenario.src_size as f64 * scenario.keep_fraction) as usize;
            let mut d = src_data.clone();
            // Scramble the fraction that should differ
            let mut state: u64 = 99;
            for byte in &mut d[keep_bytes..] {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *byte = (state >> 40) as u8;
            }
            d
        } else {
            src_data.clone()
        };
        std::fs::write(&dest_rsync, &dest_data).expect("write rsync dest");
        std::fs::write(&dest_prsync, &dest_data).expect("write prsync dest");

        // Warm page cache for both destinations
        let _ = std::fs::read(&dest_rsync).ok();
        let _ = std::fs::read(&dest_prsync).ok();
    }

    let prsync_bin = env!("CARGO_BIN_EXE_prsync");
    let dest_rsync_str = dest_rsync.to_string_lossy().to_string();
    let dest_prsync_str = dest_prsync.to_string_lossy().to_string();
    let src_str = src.to_string_lossy().to_string();

    // Warm up source cache
    let _ = std::fs::read(&src).ok();

    // ── Run rsync ──────────────────────────────────────────────
    let rsync_time = measure(|| {
        let output = Command::new("rsync")
            .args(["--whole-file", &src_str, &dest_rsync_str])
            .output()
            .expect("rsync execution failed");
        if !output.status.success() {
            eprintln!("rsync error: {}", String::from_utf8_lossy(&output.stderr));
        }
    });

    // ── Run prsync ─────────────────────────────────────────────
    let prsync_time = measure(|| {
        let output = Command::new(prsync_bin)
            .args([&src_str, &dest_prsync_str])
            .output()
            .expect("prsync execution failed");
        if !output.status.success() {
            eprintln!("prsync error: {}", String::from_utf8_lossy(&output.stderr));
        }
    });

    // ── Report ─────────────────────────────────────────────────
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

    println!(
        "{:<25} {:>8.3}s {:>8.3}s {:>7.2}× {:>9.1} {:>9.1}",
        scenario.name, rsync_secs, prsync_secs, ratio, rsync_mbps, prsync_mbps,
    );
}

// ── Scenario D: 10k small files (directory sync) ──────────────

fn run_directory_scenario() {
    println!("── Scenario D: 10k small files (directory sync) ──────");

    // ── Build source directory tree ────────────────────────────
    let src_dir = tempfile::tempdir().expect("tempdir");
    let src_root = src_dir.path().join("src");
    std::fs::create_dir_all(&src_root).expect("create src root");

    eprint!(
        "  Generating {} files ({NUM_DIRS} dirs × {FILES_PER_DIR} files, {}) ... ",
        TOTAL_SMALL_FILES,
        bytes_human(SMALL_FILE_SIZE * TOTAL_SMALL_FILES as u64)
    );

    for d in 0..NUM_DIRS {
        let dir_path = src_root.join(format!("dir_{:04}", d));
        std::fs::create_dir_all(&dir_path).expect("create dir");

        for f in 0..FILES_PER_DIR {
            let file_path = dir_path.join(format!("file_{:04}.dat", f));
            // Use deterministic content based on path hash
            let content = directory_file_content(d, f);
            std::fs::write(&file_path, &content).expect("write file");
        }
    }
    eprintln!("done");

    // ── Rsync copy ─────────────────────────────────────────────
    let dest_rsync = dir_path_sibling(&src_root, "dest_rsync");
    let rsync_time = measure(|| {
        let output = Command::new("rsync")
            .args([
                "-r",
                "--whole-file",
                &format!("{}/", src_root.to_string_lossy()),
                &format!("{}/", dest_rsync.to_string_lossy()),
            ])
            .output()
            .expect("rsync dir execution failed");
        if !output.status.success() {
            eprintln!("rsync error: {}", String::from_utf8_lossy(&output.stderr));
        }
    });

    // Clean rsync dest
    std::fs::remove_dir_all(&dest_rsync).ok();

    // ── Prsync copy ────────────────────────────────────────────
    let prsync_bin = env!("CARGO_BIN_EXE_prsync");
    let dest_prsync = dir_path_sibling(&src_root, "dest_prsync");
    let prsync_time = measure(|| {
        let output = Command::new(prsync_bin)
            .args([
                "-r",
                &src_root.to_string_lossy(),
                &dest_prsync.to_string_lossy(),
            ])
            .output()
            .expect("prsync dir execution failed");
        if !output.status.success() {
            eprintln!("prsync error: {}", String::from_utf8_lossy(&output.stderr));
        }
    });

    // ── Report ─────────────────────────────────────────────────
    let total_bytes = SMALL_FILE_SIZE * TOTAL_SMALL_FILES as u64;
    let rsync_secs = rsync_time.as_secs_f64();
    let prsync_secs = prsync_time.as_secs_f64();
    let ratio = if prsync_secs > 0.0 {
        rsync_secs / prsync_secs
    } else {
        f64::INFINITY
    };
    let rsync_mbps = if rsync_secs > 0.0 {
        total_bytes as f64 / rsync_secs / 1_048_576.0
    } else {
        0.0
    };
    let prsync_mbps = if prsync_secs > 0.0 {
        total_bytes as f64 / prsync_secs / 1_048_576.0
    } else {
        0.0
    };

    println!(
        "{:<25} {:>8.3}s {:>8.3}s {:>7.2}× {:>9.1} {:>9.1}",
        "10k_files", rsync_secs, prsync_secs, ratio, rsync_mbps, prsync_mbps,
    );
}

/// Generate deterministic content for a directory file.
fn directory_file_content(dir_idx: usize, file_idx: usize) -> Vec<u8> {
    let seed = (dir_idx as u64) << 32 | file_idx as u64;
    let mut data = Vec::with_capacity(SMALL_FILE_SIZE as usize);
    let mut state = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    for _ in 0..SMALL_FILE_SIZE {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}

fn dir_path_sibling(base: &std::path::Path, name: &str) -> PathBuf {
    let parent = base.parent().expect("parent exists");
    parent.join(name)
}

// ── Scenario E: Delta efficiency sweep ──────────────────────────

fn run_delta_efficiency() {
    println!("── Scenario E: Delta efficiency (100 MB at various change levels) ────");
    println!(
        "{:<25} {:>12} {:>12} {:>12} {:>12} {:>12} {:>12}",
        "Change", "rsync(s)", "prsync(s)", "ratio", "rsync/MB/s", "prsync/MB/s", "delta_eff%"
    );
    println!("{}", "─".repeat(105));

    let size: u64 = 100 << 20; // 100 MB
    let prsync_bin = env!("CARGO_BIN_EXE_prsync");

    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("source.dat");
    let src_data = generate_data(size);
    std::fs::write(&src, &src_data).expect("write source");

    for &change_pct in &[0.0, 0.5, 1.0, 2.0, 5.0, 10.0, 25.0, 50.0] {
        // Build destination
        let dest_rsync = dir
            .path()
            .join(format!("dest_rsync_{}.dat", change_pct as u8));
        let dest_prsync = dir
            .path()
            .join(format!("dest_prsync_{}.dat", change_pct as u8));
        let mut dest_data = src_data.clone();

        if change_pct > 0.0 {
            let num_changes = ((size as f64) * change_pct / 100.0) as usize;
            let mut state: u64 = 123;
            for _ in 0..num_changes {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let pos = (state >> 40) as usize % size as usize;
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                dest_data[pos] = (state >> 40) as u8;
            }
        }
        std::fs::write(&dest_rsync, &dest_data).expect("write dest_rsync");
        std::fs::write(&dest_prsync, &dest_data).expect("write dest_prsync");
        let _ = std::fs::read(&dest_rsync).ok();
        let _ = std::fs::read(&dest_prsync).ok();

        let src_str = src.to_string_lossy().to_string();
        let dest_r = dest_rsync.to_string_lossy().to_string();
        let dest_p = dest_prsync.to_string_lossy().to_string();

        // Warm cache
        let _ = std::fs::read(&src).ok();

        // ── rsync (always sends full file with --whole-file) ───
        let rsync_time = measure(|| {
            let output = Command::new("rsync")
                .args(["--whole-file", &src_str, &dest_r])
                .output()
                .expect("rsync exec");
            if !output.status.success() {
                eprintln!("rsync err: {}", String::from_utf8_lossy(&output.stderr));
            }
        });

        // ── prsync (delta-aware) ────────────────────────────────
        let prsync_time = measure(|| {
            let output = Command::new(prsync_bin)
                .args([&src_str, &dest_p])
                .output()
                .expect("prsync exec");
            if !output.status.success() {
                eprintln!("prsync err: {}", String::from_utf8_lossy(&output.stderr));
            }
        });

        let rsync_secs = rsync_time.as_secs_f64();
        let prsync_secs = prsync_time.as_secs_f64();
        let ratio = if prsync_secs > 0.0 {
            rsync_secs / prsync_secs
        } else {
            f64::INFINITY
        };
        let rsync_mbps = if rsync_secs > 0.0 {
            size as f64 / rsync_secs / 1_048_576.0
        } else {
            0.0
        };
        let prsync_mbps = if prsync_secs > 0.0 {
            size as f64 / prsync_secs / 1_048_576.0
        } else {
            0.0
        };

        // Delta efficiency: how much did prsync actually send?
        // We approximate by file size delta (not exact, but indicative).
        let dest_meta = std::fs::metadata(&dest_p).ok();
        let eff = if change_pct == 0.0 {
            // Identical → ideally 0 bytes sent (just metadata)
            let src_meta = std::fs::metadata(&src).ok();
            if let (Some(sm), Some(dm)) = (src_meta, dest_meta) {
                if sm.len() == dm.len() {
                    0.0 // identical means no data sent
                } else {
                    (dm.len() as f64 / sm.len() as f64) * 100.0
                }
            } else {
                0.0
            }
        } else {
            // For changed files, approximate efficiency from size difference
            // (not perfect — prsync may send less due to chunk matching)
            if let Some(dm) = dest_meta {
                if dm.len() == size {
                    // Same size, but content changed — prsync delta
                    // We can't easily get exact bytes_sent from subprocess
                    // without parsing --stats output. Use time ratio as proxy.
                    (prsync_secs / rsync_secs * 100.0).min(100.0)
                } else {
                    ((dm.len() as f64 / size as f64) * 100.0).min(100.0)
                }
            } else {
                0.0
            }
        };

        println!(
            "{:<25} {:>8.3}s {:>8.3}s {:>7.2}× {:>9.1} {:>9.1} {:>7.1}%",
            format!("change_{}%", change_pct as u8),
            rsync_secs,
            prsync_secs,
            ratio,
            rsync_mbps,
            prsync_mbps,
            eff,
        );
    }
}

// ── Helpers ─────────────────────────────────────────────────────

/// Generate deterministic test data using an LCG.
fn generate_data(size: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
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
