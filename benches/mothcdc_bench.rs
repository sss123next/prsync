//! MothCDC chunking micro-benchmarks.
//!
//! Measures:
//! - Sequential [`Chunker`] throughput (MothCDC, flat chunks)
//! - Segment-level iterator throughput (caterpillar-coalesced)
//! - [`ParallelChunker`] throughput on large files
//! - Metadata efficiency on repetitive data

use std::hint::black_box;

use criterion::{criterion_group, Criterion};

use prsync::scan::chunker::Chunker;
use prsync::scan::moth_chunker::{segment_all, flat_chunk_count};
use prsync::scan::parallel_chunker::ParallelChunker;

/// Test file sizes (keep 256 MiB for parallel).
const SIZES: &[u64] = &[1 << 20, 1 << 24, 1 << 28]; // 1 MiB, 16 MiB, 256 MiB

/// Target chunk sizes.
const TARGETS: &[u64] = &[16 * 1024, 64 * 1024, 256 * 1024];

// ── Sequential Chunker ──────────────────────────────────────────

fn bench_sequential_throughput(c: &mut Criterion) {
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

// ── Segment iterator (caterpillar-preserving) ───────────────────

fn bench_segments_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("chunker/segments");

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
                        let segments = segment_all(black_box(data), target);
                        black_box(segments.len())
                    });
                },
            );
        }
    }
    group.finish();
}

// ── ParallelChunker ─────────────────────────────────────────────

fn bench_parallel_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("chunker/parallel");

    for &size in &[1 << 24, 1 << 28] {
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
                        let chunker = ParallelChunker::new(black_box(size), target);
                        let chunks = chunker.chunk_all(black_box(data));
                        black_box(chunks.len())
                    });
                },
            );
        }
    }
    group.finish();
}

// ── Data-pattern sensitivity ────────────────────────────────────

fn bench_data_patterns(c: &mut Criterion) {
    let mut group = c.benchmark_group("chunker/patterns");

    let patterns: Vec<(&str, Vec<u8>)> = vec![
        ("random", {
            use rand::Rng;
            let mut rng = rand::thread_rng();
            (0..16 << 20).map(|_| rng.gen()).collect()
        }),
        ("zeroes", vec![0u8; 16 << 20]),
        ("repeating_1K", {
            let pattern: Vec<u8> = (0..1024).map(|i| (i * 17) as u8).collect();
            let mut data = Vec::with_capacity(16 << 20);
            while data.len() < 16 << 20 {
                data.extend_from_slice(&pattern);
            }
            data
        }),
    ];

    for (name, data) in &patterns {
        group.bench_with_input(format!("seq_{name}"), data, |b, data| {
            b.iter(|| {
                let chunker = Chunker::new(black_box(data.len() as u64), 64 * 1024);
                let chunks = chunker.chunk_all(black_box(data));
                black_box(chunks.len())
            });
        });

        // Segment iterator (same data)
        group.bench_with_input(format!("seg_{name}"), data, |b, data| {
            b.iter(|| {
                let segments = segment_all(black_box(data), 64 * 1024);
                black_box(segments.len())
            });
        });
    }

    group.finish();
}

// ── Metadata efficiency analysis ────────────────────────────────

/// Analyse chunk/segment counts for various patterns.
fn analyse_metadata_efficiency() {
    println!("\n═══ Metadata Efficiency Analysis (MothCDC) ═══════════════\n");
    println!(
        "{:<20} | {:<10} | {:<10} | {:<12} | {:<8}",
        "Pattern", "File size", "Target", "Flat chunks #", "Segments #"
    );
    println!("{}", "-".repeat(75));

    let patterns: Vec<(&str, Vec<u8>)> = vec![
        ("pseudorandom", {
            use rand::Rng;
            let mut rng = rand::thread_rng();
            (0..1 << 24).map(|_| rng.gen()).collect()
        }),
        ("zeroes", vec![0u8; 1 << 24]),
        ("repeating 1K", {
            let pattern: Vec<u8> = (0..1024).map(|i| (i * 17) as u8).collect();
            let mut data = Vec::with_capacity(1 << 24);
            while data.len() < 1 << 24 {
                data.extend_from_slice(&pattern);
            }
            data
        }),
        ("const byte", vec![0x42u8; 1 << 24]),
    ];

    for (name, data) in &patterns {
        for &target in &[16 * 1024, 64 * 1024, 256 * 1024] {
            let _fast_chunks = Chunker::new(data.len() as u64, target).chunk_all(data);
            let moth_segments = segment_all(data, target);

            let caterpillar_ratio = if moth_segments.len() > 0 {
                (moth_segments.iter().filter(|s| s.is_caterpillar()).count() as f64
                    / moth_segments.len() as f64)
                    * 100.0
            } else {
                0.0
            };

            println!(
                "{:<20} | {:<10} | {:<10} | {:<12} | {:<8} ({:.0}% caterpillars)",
                name,
                bytes_human(data.len() as u64),
                bytes_human(target),
                flat_chunk_count(&moth_segments),
                moth_segments.len(),
                caterpillar_ratio,
            );
        }
    }
    println!();
}

// ── Helper ──────────────────────────────────────────────────────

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

fn main() {
    analyse_metadata_efficiency();
    throughput_benches();
}

criterion_group!(
    throughput_benches,
    bench_sequential_throughput,
    bench_segments_throughput,
    bench_parallel_throughput,
    bench_data_patterns,
);
