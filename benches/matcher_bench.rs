//! RsyncMatcher micro-benchmarks.
//!
//! Measures the two critical operations of the rsync-compatible delta
//! matching engine:
//!
//! 1. **index_blocks()** — builds the weak+strong hash table from
//!    destination data. O(n) in destination size, dominated by xxh128
//!    hashing of each block.
//!
//! 2. **match_source()** — scans source with a rolling checksum,
//!    looking up weak hashes and confirming with strong hashes. O(n)
//!    in source size, dominated by byte-by-byte rolling and hash-table
//!    lookups.
//!
//! These benchmarks cover:
//! - Various file sizes (1 MiB, 16 MiB, 64 MiB)
//! - Various block sizes (256, 700 [rsync default], 1024)
//! - Identical files (best case — all-match)
//! - Different files (worst case — no matches)
//! - Partial overlap (realistic case)
//!
//! Results guide optimal block size selection and help track
//! performance regressions in the matching engine.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use prsync::delta::rsync_matcher::RsyncMatcher;

/// File sizes for benchmarking.
const FILE_SIZES: &[u64] = &[
    1 << 20,   // 1 MiB
    1 << 24,   // 16 MiB
    1 << 26,   // 64 MiB
];

/// Block sizes to test.
const BLOCK_SIZES: &[u32] = &[
    256,    // small blocks → more index entries, higher precision
    700,    // rsync default block size
    1024,   // 1 KiB blocks
];

// ── index_blocks() benchmarks ───────────────────────────────────

fn bench_index_blocks(c: &mut Criterion) {
    let mut group = c.benchmark_group("matcher/index_blocks");

    for &file_size in FILE_SIZES {
        let data = vec![0xABu8; file_size as usize];

        for &block_size in BLOCK_SIZES {
            group.bench_with_input(
                format!("{}_bs{}", bytes_human(file_size), block_size),
                &data,
                |b, data| {
                    b.iter(|| {
                        let mut matcher = RsyncMatcher::new(block_size);
                        matcher.index_blocks(black_box(data));
                        black_box(matcher.num_blocks());
                    });
                },
            );
        }
    }
    group.finish();
}

// ── match_source() benchmarks ───────────────────────────────────

/// Benchmark `match_source()` with **identical** source and dest.
/// Best case: every block matches, minimal literal data.
fn bench_match_identical(c: &mut Criterion) {
    let mut group = c.benchmark_group("matcher/match_identical");

    for &file_size in &[1 << 20, 1 << 24] {
        let data = vec![0xABu8; file_size as usize];

        for &block_size in &[700, 1024] {
            // Pre-index
            let mut matcher = RsyncMatcher::new(block_size);
            matcher.index_blocks(&data);

            group.bench_with_input(
                format!("{}_bs{}", bytes_human(file_size), block_size),
                &data,
                |b, data| {
                    b.iter(|| {
                        let results = matcher.match_source(black_box(data));
                        black_box(results.len());
                    });
                },
            );
        }
    }
    group.finish();
}

/// Benchmark `match_source()` with **completely different** source
/// and dest. Worst case: no matches, all data is literal.
fn bench_match_different(c: &mut Criterion) {
    let mut group = c.benchmark_group("matcher/match_different");

    for &file_size in &[1 << 20, 1 << 24] {
        let src = vec![0xABu8; file_size as usize];
        let dst = vec![0xCDu8; file_size as usize];

        for &block_size in &[700, 1024] {
            let mut matcher = RsyncMatcher::new(block_size);
            matcher.index_blocks(&dst);

            group.bench_with_input(
                format!("{}_bs{}", bytes_human(file_size), block_size),
                &src,
                |b, src| {
                    b.iter(|| {
                        let results = matcher.match_source(black_box(src));
                        black_box(results.len());
                    });
                },
            );
        }
    }
    group.finish();
}

/// Benchmark `match_source()` with **partial overlap**.
/// First half of source matches dest, second half is different.
/// Realistic scenario for incremental sync.
fn bench_match_partial(c: &mut Criterion) {
    let mut group = c.benchmark_group("matcher/match_partial");

    for &file_size in &[1 << 20, 1 << 24] {
        let half = (file_size / 2) as usize;
        let mut src = vec![0xABu8; file_size as usize];
        let mut dst = vec![0xABu8; file_size as usize];
        // Second half differs
        for i in half..src.len() {
            src[i] = 0x01;
            dst[i] = 0x02;
        }

        for &block_size in &[700, 1024] {
            let mut matcher = RsyncMatcher::new(block_size);
            matcher.index_blocks(&dst);

            group.bench_with_input(
                format!("{}_bs{}", bytes_human(file_size), block_size),
                &src,
                |b, src| {
                    b.iter(|| {
                        let results = matcher.match_source(black_box(src));
                        black_box(results.len());
                    });
                },
            );
        }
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
    bench_index_blocks,
    bench_match_identical,
    bench_match_different,
    bench_match_partial,
);
criterion_main!(benches);
