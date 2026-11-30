//! Rolling checksum (Adler-32) micro-benchmarks.
//!
//! Measures throughput of the SIMD-accelerated Adler-32 implementation
//! vs the portable scalar path for various data sizes. Also benchmarks
//! `RollingChecksum::from_window()` initialisation and byte-by-byte
//! `roll()` updates (which is the hot loop in rsync matching).
//!
//! Results help verify SIMD speedup (expected: 3-8× on SSE4.2, 5-12×
//! on AVX2 for large buffers) and measure rolling-window throughput
//! (critical for rsync-compat delta matching).

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use prsync::hash::rolling::{adler32, adler32_scalar, RollingChecksum};

/// Data sizes for benchmarking: from below SIMD threshold (64B) up to
/// large multi-megabyte buffers.
const DATA_SIZES: &[usize] = &[
    16,         // tiny — below any SIMD threshold
    64,         // SIMD dispatch threshold in adler32_ab
    128,        // 2 × SSE4.2 batch
    256,        // 8 × SSE4.2 batch / 4 × AVX2 batch
    1024,       // 1 KiB
    16 * 1024,  // 16 KiB — min FastCDC chunk
    64 * 1024,  // 64 KiB — default target chunk
    256 * 1024, // 256 KiB — large chunk
    1 << 20,    // 1 MiB
    1 << 24,    // 16 MiB
];

fn bench_adler32_dispatch(c: &mut Criterion) {
    let mut group = c.benchmark_group("rolling/adler32_dispatch");

    for &size in DATA_SIZES {
        let data = vec![0xABu8; size];

        group.bench_with_input(
            format!("{}", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let h = adler32(black_box(data));
                    black_box(h);
                });
            },
        );
    }
    group.finish();
}

fn bench_adler32_scalar(c: &mut Criterion) {
    let mut group = c.benchmark_group("rolling/adler32_scalar");

    for &size in DATA_SIZES {
        let data = vec![0xABu8; size];

        group.bench_with_input(
            format!("{}", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let (a, b) = adler32_scalar(black_box(data));
                    black_box((a, b));
                });
            },
        );
    }
    group.finish();
}

/// Benchmark the whole-buffer Adler-32 with random data to exercise
/// all code paths (SIMD handles repetitive and random data identically,
/// but it's good to verify no branch mispredictions for random content).
fn bench_adler32_random(c: &mut Criterion) {
    use rand::Rng;

    let mut group = c.benchmark_group("rolling/adler32_random");
    let mut rng = rand::thread_rng();

    for &size in &[16 * 1024, 64 * 1024, 1 << 20] {
        let data: Vec<u8> = (0..size).map(|_| rng.gen()).collect();

        group.bench_with_input(
            format!("{}_dispatch", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let h = adler32(black_box(data));
                    black_box(h);
                });
            },
        );

        group.bench_with_input(
            format!("{}_scalar", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let h = adler32_scalar(black_box(data));
                    black_box(h);
                });
            },
        );
    }
    group.finish();
}

/// Benchmark `RollingChecksum::from_window()` — initial window setup
/// that uses the SIMD dispatch internally.
fn bench_rolling_from_window(c: &mut Criterion) {
    let mut group = c.benchmark_group("rolling/from_window");

    for &size in DATA_SIZES {
        let data = vec![0xABu8; size];
        let window_len = size as u32;

        group.bench_with_input(
            format!("{}", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let mut rc = RollingChecksum::new(window_len);
                    rc.from_window(black_box(data));
                    black_box(rc.value());
                });
            },
        );
    }
    group.finish();
}

/// Benchmark byte-by-byte `roll()` updates — this is the inner loop
/// of rsync-compat matching. Measures how fast we can slide a window
/// over a buffer.
fn bench_rolling_roll_through(c: &mut Criterion) {
    let mut group = c.benchmark_group("rolling/roll_through");

    let window_size: u32 = 700; // rsync default block size
    let data_sizes = &[16 * 1024, 64 * 1024, 256 * 1024, 1 << 20];

    for &size in data_sizes {
        let data = vec![0xCDu8; size];

        group.bench_with_input(
            format!("{}", bytes_human(size as u64)),
            &data,
            |b, data| {
                b.iter(|| {
                    let mut rc = RollingChecksum::new(window_size);
                    rc.from_window(&data[..window_size as usize]);

                    for i in window_size as usize..data.len() {
                        rc.roll(data[i - window_size as usize], data[i]);
                    }
                    black_box(rc.value());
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
    bench_adler32_dispatch,
    bench_adler32_scalar,
    bench_adler32_random,
    bench_rolling_from_window,
    bench_rolling_roll_through,
);
criterion_main!(benches);
