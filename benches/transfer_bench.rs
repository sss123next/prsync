//! Pipeline micro-benchmarks — local file sync throughput.
//!
//! Measures end-to-end `sync_file()` and `sync_file_parallel()` for
//! various file sizes and change patterns.
//!
//! Scenarios:
//! - Fresh copy (no destination): 1 MiB, 16 MiB, 256 MiB
//! - Incremental sync at various change levels: 0%, 1%, 5%, 25%, 50%
//! - Delta efficiency report (bytes_sent / total_bytes ratio)

use std::path::PathBuf;

use std::hint::black_box;

use clap::Parser;
use criterion::{criterion_group, criterion_main, Criterion};

use prsync::cli::args::Args;
use prsync::transfer::pipeline::{sync_file, sync_file_parallel};

/// Create a temporary file with given size and content pattern.
fn create_temp_file(size: u64, fill_byte: u8) -> (PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bench.dat");
    let data = vec![fill_byte; size as usize];
    std::fs::write(&path, &data).expect("write");
    (path, dir)
}

/// Create a temporary file with given size and RNG-filled content.
fn create_temp_file_rng(size: u64) -> (PathBuf, tempfile::TempDir) {
    use rand::Rng;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("bench.dat");
    let mut rng = rand::thread_rng();
    let data: Vec<u8> = (0..size).map(|_| rng.gen()).collect();
    std::fs::write(&path, &data).expect("write");
    (path, dir)
}

// ── Fresh copy ─────────────────────────────────────────────────

fn bench_sync_fresh_copy(c: &mut Criterion) {
    let mut group = c.benchmark_group("pipeline/fresh");

    for &size in &[1 << 20, 1 << 24, 1 << 28] {
        // 1 MiB, 16 MiB, 256 MiB
        let (src, _src_dir) = if size <= 1 << 24 {
            create_temp_file(size, 0xAB)
        } else {
            create_temp_file_rng(size)
        };

        group.bench_with_input(
            format!("{}_sequential", bytes_human(size)),
            &size,
            |b, _| {
                let dest_dir = tempfile::tempdir().expect("tempdir");
                let dest = dest_dir.path().join("dest.dat");
                let args = Args::parse_from(&["prsync", "--stats"]);
                b.iter(|| {
                    let _ = sync_file(black_box(&src), black_box(&dest), black_box(&args)).ok();
                });
            },
        );

        group.bench_with_input(
            format!("{}_parallel", bytes_human(size)),
            &size,
            |b, _| {
                let dest_dir = tempfile::tempdir().expect("tempdir");
                let dest = dest_dir.path().join("dest.dat");
                let args = Args::parse_from(&["prsync", "--stats"]);
                b.iter(|| {
                    let _ = sync_file_parallel(black_box(&src), black_box(&dest), black_box(&args)).ok();
                });
            },
        );
    }
    group.finish();
}

// ── Incremental sync with various change levels ─────────────────

/// Helper: run incremental benchmark for one change level.
fn bench_incremental_at(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    size: u64,
    change_pct: f64,
    label: &str,
) {
    use rand::Rng;

    let (src, _src_dir) = create_temp_file_rng(size);

    // Create destination with `change_pct` of bytes changed
    let dest_dir = tempfile::tempdir().expect("tempdir");
    let dest = dest_dir.path().join("dest.dat");
    let src_data = std::fs::read(&src).expect("read src");
    let mut dest_data = src_data.clone();
    let mut rng = rand::thread_rng();

    if change_pct > 0.0 {
        let num_changes = ((size as f64) * change_pct / 100.0) as usize;
        for _ in 0..num_changes {
            let pos = rng.gen_range(0..size as usize);
            dest_data[pos] = rng.gen();
        }
    }
    // For 0% change, dest_data == src_data (identical)
    std::fs::write(&dest, &dest_data).expect("write dest");

    let args = Args::parse_from(&["prsync", "--stats"]);

    // Sequential
    group.bench_function(format!("{}_sequential_{}", label, change_pct as u8), |b| {
        b.iter(|| {
            let stats = sync_file(black_box(&src), black_box(&dest), black_box(&args));
            black_box(stats);
        });
    });

    // Parallel
    group.bench_function(format!("{}_parallel_{}", label, change_pct as u8), |b| {
        b.iter(|| {
            let stats = sync_file_parallel(black_box(&src), black_box(&dest), black_box(&args));
            black_box(stats);
        });
    });
}

fn bench_sync_incremental(c: &mut Criterion) {
    let mut group = c.benchmark_group("pipeline/incremental");

    // Test with 16 MiB files at various change levels
    let size = 1 << 24; // 16 MiB

    for &change_pct in &[0.0, 1.0, 5.0, 25.0, 50.0] {
        bench_incremental_at(&mut group, size, change_pct, "16MiB");
    }

    group.finish();
}

// ── Delta efficiency measurement ────────────────────────────────

/// Benchmark that measures delta efficiency: how much data is actually
/// transferred vs the total file size. Lower is better (less data sent).
///
/// This is a parameter-sweep benchmark: for each change level, we
/// report both time and the efficiency ratio.
fn bench_delta_efficiency(c: &mut Criterion) {
    let mut group = c.benchmark_group("pipeline/delta_efficiency");

    let size = 1 << 24; // 16 MiB — large enough for meaningful chunking
    let (src, _src_dir) = create_temp_file_rng(size);

    for &change_pct in &[0.0, 0.5, 1.0, 2.0, 5.0, 10.0, 25.0, 50.0] {
        use rand::Rng;

        // Build destination with controlled change
        let dest_dir = tempfile::tempdir().expect("tempdir");
        let dest = dest_dir.path().join("dest.dat");
        let src_data = std::fs::read(&src).expect("read src");
        let mut dest_data = src_data.clone();
        let mut rng = rand::thread_rng();

        if change_pct > 0.0 {
            let num_changes = ((size as f64) * change_pct / 100.0) as usize;
            for _ in 0..num_changes {
                let pos = rng.gen_range(0..size as usize);
                dest_data[pos] = rng.gen();
            }
        }
        std::fs::write(&dest, &dest_data).expect("write dest");

        let args = Args::parse_from(&["prsync", "--stats"]);

        group.bench_function(format!("chg{}%_sequential", change_pct as u8), |b| {
            b.iter(|| {
                let stats = sync_file(black_box(&src), black_box(&dest), black_box(&args))
                    .expect("sync_file failed");
                // Capture efficiency: bytes_sent / total_bytes
                let efficiency = if stats.total_bytes > 0 {
                    stats.bytes_sent as f64 / stats.total_bytes as f64
                } else {
                    1.0
                };
                black_box((stats, efficiency));
            });
        });

        group.bench_function(format!("chg{}%_parallel", change_pct as u8), |b| {
            b.iter(|| {
                let stats = sync_file_parallel(black_box(&src), black_box(&dest), black_box(&args))
                    .expect("sync_file_parallel failed");
                let efficiency = if stats.total_bytes > 0 {
                    stats.bytes_sent as f64 / stats.total_bytes as f64
                } else {
                    1.0
                };
                black_box((stats, efficiency));
            });
        });
    }

    group.finish();
}

fn bytes_human(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    format!("{:.0}{}", size, UNITS[unit_idx])
}

criterion_group!(
    benches,
    bench_sync_fresh_copy,
    bench_sync_incremental,
    bench_delta_efficiency,
);
criterion_main!(benches);
