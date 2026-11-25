//! FastCDC chunker micro-benchmarks.
//!
//! Measures chunking throughput for different file sizes and target
//! chunk sizes. Results help pick optimal default target sizes and
//! evaluate parallel-chunker speedup.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use prsync::scan::chunker::Chunker;

const SIZES: &[u64] = &[
    1 << 20,   // 1 MiB
    1 << 24,   // 16 MiB
    1 << 28,   // 256 MiB
];

const TARGETS: &[u64] = &[
    16 * 1024,    // 16 KiB — small files
    64 * 1024,    // 64 KiB — default
    256 * 1024,   // 256 KiB — large files
];

fn bench_chunker_sequential(c: &mut Criterion) {
    let mut group = c.benchmark_group("chunker/sequential");

    for &size in SIZES {
        let data = vec![0xABu8; size as usize];

        for &target in TARGETS {
            if target > size {
                continue;
            }

            group.bench_with_input(
                format!("{}_target_{}", bytes_human(size), bytes_human(target)),
                &data,
                |b, data| {
                    b.iter(|| {
                        let chunker = Chunker::new(black_box(size), target);
                        let chunks = chunker.chunk_all(black_box(data));
                        black_box(chunks.len())
                    });
                },
            );
        }
    }
    group.finish();
}

fn bench_chunker_random_data(c: &mut Criterion) {
    use rand::Rng;

    let mut group = c.benchmark_group("chunker/random");

    for &size in &[1 << 20, 1 << 24] {
        let mut rng = rand::thread_rng();
        let data: Vec<u8> = (0..size).map(|_| rng.gen()).collect();

        group.bench_with_input(
            format!("{}_random", bytes_human(size)),
            &data,
            |b, data| {
                b.iter(|| {
                    let chunker = Chunker::new(black_box(size), 64 * 1024);
                    let chunks = chunker.chunk_all(black_box(data));
                    black_box(chunks.len())
                });
            },
        );
    }
    group.finish();
}

fn bench_parallel_chunker(c: &mut Criterion) {
    use prsync::scan::parallel_chunker::ParallelChunker;

    let mut group = c.benchmark_group("chunker/parallel");

    for &size in &[1 << 24, 1 << 28] {
        let data = vec![0xABu8; size as usize];

        group.bench_with_input(
            format!("{}_parallel", bytes_human(size)),
            &data,
            |b, data| {
                b.iter(|| {
                    let chunker = ParallelChunker::new(black_box(size), 64 * 1024);
                    let chunks = chunker.chunk_all(black_box(data));
                    black_box(chunks.len())
                });
            },
        );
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
    bench_chunker_sequential,
    bench_chunker_random_data,
    bench_parallel_chunker,
);
criterion_main!(benches);
