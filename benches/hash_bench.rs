//! Hash algorithm micro-benchmarks — xxh128 vs BLAKE3.
//!
//! Measures hash throughput for various chunk sizes typically produced
//! by FastCDC (16 KiB, 64 KiB, 256 KiB, 1 MiB). Both algorithms produce
//! 128-bit (16-byte) digests.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use prsync::hash;
use prsync::hash::HashAlgo;

const CHUNK_SIZES: &[usize] = &[
    16 * 1024,    // 16 KiB — min chunk
    64 * 1024,    // 64 KiB — typical small-file target
    256 * 1024,   // 256 KiB — typical large-file target
    1 << 20,      // 1 MiB — max chunk
    1 << 24,      // 16 MiB — large single chunk
];

/// Benchmark single-hash throughput for both algorithms.
fn bench_hash_single(c: &mut Criterion) {
    for &algo in &[HashAlgo::Xxh128, HashAlgo::Blake3] {
        let mut group = c.benchmark_group(algo_label(algo));

        for &size in CHUNK_SIZES {
            // Random data (typical chunk)
            let data = vec![0xCDu8; size];
            group.bench_with_input(
                format!("{}_random", bytes_human(size as u64)),
                &data,
                |b, data| {
                    b.iter(|| {
                        let h = hash::hash(algo, black_box(data));
                        black_box(h)
                    });
                },
            );

            // Repetitive data (all zeros — tests hash internal path)
            let rep_data = vec![0x00u8; size];
            group.bench_with_input(
                format!("{}_zeros", bytes_human(size as u64)),
                &rep_data,
                |b, data| {
                    b.iter(|| {
                        let h = hash::hash(algo, black_box(data));
                        black_box(h)
                    });
                },
            );
        }
        group.finish();
    }
}

/// Bulk hashing benchmark — process many chunks serially.
fn bench_hash_bulk(c: &mut Criterion) {
    use prsync::scan::chunker::Chunker;

    let mut group = c.benchmark_group("hash/bulk");

    // Create a 64 MiB file and chunk it (target 64 KiB chunks)
    let size = 64u64 << 20;
    let data = vec![0xEFu8; size as usize];
    let chunker = Chunker::new(size, 64 * 1024);
    let chunks = chunker.chunk_all(&data);

    for &algo in &[HashAlgo::Xxh128, HashAlgo::Blake3] {
        let label = algo_label(algo);

        group.bench_function(format!("{label}_serial"), |b| {
            b.iter(|| {
                let mut count: u64 = 0;
                for c in &chunks {
                    let start = c.offset as usize;
                    let end = start + c.length as usize;
                    black_box(hash::hash(algo, &data[start..end]));
                    count += 1;
                }
                black_box(count)
            });
        });
    }

    // Parallel chunk hashing (uses hash_default = xxh128 internally)
    group.bench_function("xxh128_parallel", |b| {
        b.iter(|| {
            let mut chunks_clone = chunks.clone();
            hash::hash_chunks_parallel(&mut chunks_clone, &data);
            black_box(chunks_clone.len())
        });
    });

    group.finish();
}

fn algo_label(algo: HashAlgo) -> &'static str {
    match algo {
        HashAlgo::Xxh128 => "hash/xxh128",
        HashAlgo::Blake3 => "hash/blake3",
    }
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

criterion_group!(benches, bench_hash_single, bench_hash_bulk);
criterion_main!(benches);
