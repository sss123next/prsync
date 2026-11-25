//! xxh128 hashing micro-benchmarks.
//!
//! Measures hash throughput for various chunk sizes typically produced
//! by FastCDC (16 KiB, 64 KiB, 256 KiB, 1 MiB).

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use prsync::hash;

const CHUNK_SIZES: &[usize] = &[
    16 * 1024,    // 16 KiB — min chunk
    64 * 1024,    // 64 KiB — typical small-file target
    256 * 1024,   // 256 KiB — typical large-file target
    1 << 20,      // 1 MiB — max chunk
    1 << 24,      // 16 MiB — large single chunk
];

fn bench_hash_single(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash/single");

    for &size in CHUNK_SIZES {
        let data = vec![0xCDu8; size];
        let data_slice = data.as_slice();

        group.bench_with_input(
            format!("{}_random", bytes_human(size as u64)),
            &data_slice,
            |b, data| {
                b.iter(|| {
                    let h = hash::hash_default(black_box(data));
                    black_box(h)
                });
            },
        );
    }
    group.finish();
}

fn bench_hash_bulk(c: &mut Criterion) {
    use prsync::scan::chunker::Chunker;

    let mut group = c.benchmark_group("hash/bulk");

    // Create a 64 MiB file and chunk it, then hash all chunks
    let size = 64u64 << 20; // 64 MiB
    let data = vec![0xEFu8; size as usize];
    let chunker = Chunker::new(size, 64 * 1024);
    let chunks = chunker.chunk_all(&data);

    group.bench_function("64MiB_chunked_serial", |b| {
        b.iter(|| {
            let mut hashed = 0usize;
            for c in &chunks {
                let start = c.offset as usize;
                let end = start + c.length as usize;
                let _ = hash::hash_default(&data[start..end]);
                hashed += 1;
            }
            black_box(hashed)
        });
    });

    group.bench_function("64MiB_chunked_parallel", |b| {
        b.iter(|| {
            let mut chunks_clone = chunks.clone();
            hash::hash_chunks_parallel(&mut chunks_clone, &data);
            black_box(chunks_clone.len())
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

criterion_group!(benches, bench_hash_single, bench_hash_bulk);
criterion_main!(benches);
