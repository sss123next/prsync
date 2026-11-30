//! Compression algorithm benchmarks — zstd, lz4, zlib.
//!
//! Measures compression/decompression throughput and ratio across
//! key algorithms and levels on representative data patterns.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{criterion_group, criterion_main, Criterion, Throughput};

use prsync::compress::{self, CompressionAlgo, CompressionLevel};

/// Data sizes (keep small for reasonable bench time).
const DATA_SIZES: &[u64] = &[1 << 20]; // 1 MiB only

// ── Data patterns ───────────────────────────────────────────────

fn random_data(size: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}

fn zero_data(size: u64) -> Vec<u8> {
    vec![0u8; size as usize]
}

fn text_data(size: u64) -> Vec<u8> {
    let common = b" etaoinshrdlu";
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 99;
    for _ in 0..size {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let r = (state >> 40) as u8;
        data.push(if r < 200 { common[(r % 12) as usize] } else { b'e' });
    }
    data
}

// ── Key combos ──────────────────────────────────────────────────

struct Combo {
    algo: CompressionAlgo,
    level: u8,
    name: &'static str,
}

const KEY_COMBOS: &[Combo] = &[
    Combo { algo: CompressionAlgo::Zstd, level: 3, name: "zstd_l3" },
    Combo { algo: CompressionAlgo::Lz4,  level: 1, name: "lz4_l1" },
    Combo { algo: CompressionAlgo::Lz4,  level: 6, name: "lz4_l6" },
    Combo { algo: CompressionAlgo::Zlib, level: 6, name: "zlib_l6" },
];

// ── Custom measurement benchmark ────────────────────────────────

/// Measure throughput of N iterations, return total duration.
fn measure_throughput<F: Fn()>(f: F, min_duration: Duration) -> Duration {
    let start = Instant::now();
    let mut count = 0u64;
    loop {
        f();
        count += 1;
        if start.elapsed() >= min_duration {
            break;
        }
    }
    start.elapsed()
}

fn bench_compress_throughput(c: &mut Criterion) {
    let patterns: &[(fn(u64) -> Vec<u8>, &str)] = &[
        (random_data, "random"),
        (zero_data, "zeroes"),
        (text_data, "text"),
    ];

    for (gen, pat_name) in patterns {
        let mut group = c.benchmark_group(format!("compress/{pat_name}"));

        for &size in DATA_SIZES {
            let data = gen(size);
            group.throughput(Throughput::Bytes(size));

            // Baseline: memcpy
            group.bench_function(format!("none_{}", bytes_human(size)), |b| {
                b.iter(|| black_box(black_box(&data).to_vec()))
            });

            for combo in KEY_COMBOS {
                let compressor =
                    compress::create_compressor(combo.algo, CompressionLevel::clamp(combo.algo, combo.level));

                // Pre-compress for decompress benchmark
                let compressed = compressor.compress(&data);

                group.bench_function(format!("{}_{}_compress", combo.name, bytes_human(size)), |b| {
                    b.iter(|| compressor.compress(black_box(&data)))
                });

                group.bench_function(format!("{}_{}_decompress", combo.name, bytes_human(size)), |b| {
                    b.iter(|| compressor.decompress(black_box(&compressed)))
                });
            }
        }
        group.finish();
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

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2))
        .sample_size(20);
    targets = bench_compress_throughput
}

criterion_main!(benches);
