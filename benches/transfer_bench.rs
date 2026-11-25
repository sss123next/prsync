//! Pipeline micro-benchmarks — local file sync throughput.
//!
//! Measures end-to-end `sync_file()` and `sync_file_parallel()` for
//! various file sizes and change patterns.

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

fn bench_sync_fresh_copy(c: &mut Criterion) {
    let mut group = c.benchmark_group("pipeline/fresh");

    for &size in &[1 << 20, 1 << 24] {
        let (src, _src_dir) = create_temp_file(size, 0xAB);

        group.bench_with_input(
            format!("{}_sequential", bytes_human(size)),
            &size,
            |b, _| {
                let dest_dir = tempfile::tempdir().expect("tempdir");
                let dest = dest_dir.path().join("dest.dat");
                let args = Args::parse_from(&["prsync", "--stats"]);
                b.iter(|| {
                    let _ = sync_file(black_box(&src), black_box(&dest), black_box(&args));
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
                    let _ = sync_file_parallel(black_box(&src), black_box(&dest), black_box(&args));
                });
            },
        );
    }
    group.finish();
}

fn bench_sync_incremental(c: &mut Criterion) {
    use rand::Rng;

    let mut group = c.benchmark_group("pipeline/incremental");

    let size = 1 << 24; // 16 MiB
    let (src, _src_dir) = create_temp_file(size, 0xAB);

    // Create destination with 5% of bytes changed
    let dest_dir = tempfile::tempdir().expect("tempdir");
    let dest = dest_dir.path().join("dest.dat");
    let mut dest_data = vec![0xABu8; size as usize];
    let mut rng = rand::thread_rng();
    for _ in 0..(size / 20) {
        // 5% of bytes
        let pos = rng.gen_range(0..size);
        dest_data[pos as usize] = rng.gen();
    }
    std::fs::write(&dest, &dest_data).expect("write dest");

    let args = Args::parse_from(&["prsync", "--stats"]);

    group.bench_function("16MiB_5pct_changed_sequential", |b| {
        b.iter(|| {
            let _ = sync_file(black_box(&src), black_box(&dest), black_box(&args));
        });
    });

    group.bench_function("16MiB_5pct_changed_parallel", |b| {
        b.iter(|| {
            let _ = sync_file_parallel(black_box(&src), black_box(&dest), black_box(&args));
        });
    });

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

criterion_group!(benches, bench_sync_fresh_copy, bench_sync_incremental);
criterion_main!(benches);
