# Prsync Benchmark Report

**Date:** 2026-11-30
**Commit:** `90bb08a` — zlib removed, QUIC fixed
**Toolchain:** Rust nightly 1.102.0 (bdf712ee8), `-C target-cpu=native`
**System:** Linux, loopback (no real network)

> **zlib removed** — miniz_oxide was 9–10 MiB/s on level 6 text; DEFLATE is inherently slow.
> **QUIC fixed** — PoisonError + missing stream-data signal resolved; QUIC now benchmarks reliably.

---

## 1. Compression Throughput (criterion, 1 MiB blocks)

### Random data (incompressible)

| Algo | Compress | Decompress |
|------|----------|------------|
| none (passthrough) | 36.5 GiB/s | — |
| zstd level 3 | 3.15 GiB/s | 9.67 GiB/s |
| lz4 level 1 | 15.7 GiB/s | 21.9 GiB/s |
| lz4 level 6 | 15.4 GiB/s | 22.1 GiB/s |

### Zeroes (maximally compressible)

| Algo | Compress | Decompress |
|------|----------|------------|
| none (passthrough) | 34.5 GiB/s | — |
| zstd level 3 | 3.03 GiB/s | 12.96 GiB/s |
| lz4 level 1 | 7.47 GiB/s | 30.9 GiB/s |
| lz4 level 6 | 7.75 GiB/s | 30.2 GiB/s |

### Text (enwik8 sample)

| Algo | Compress | Decompress |
|------|----------|------------|
| none (passthrough) | 35.7 GiB/s | — |
| zstd level 3 | 91.9 MiB/s | 570 MiB/s |
| lz4 level 1 | 477 MiB/s | 2.19 GiB/s |
| lz4 level 6 | 496 MiB/s | — |

> Text is slow for zstd because enwik8 has poor compressibility at small block size; lz4 is ~5× faster on compress.

---

## 2. Hashing Throughput (criterion)

| Algo | 16 KiB | 64 KiB | 256 KiB | 1 MiB | 16 MiB |
|------|--------|--------|---------|-------|--------|
| **xxh128** random | 340 ns | 1.34 µs | 5.67 µs | 23.2 µs | 413 µs |
| **xxh128** zeros | 333 ns | 1.26 µs | 5.37 µs | 21.2 µs | 333 µs |
| **blake3** random | 3.89 µs | 15.5 µs | 61.7 µs | 248 µs | — |
| **blake3** zeros | 3.89 µs | 15.2 µs | 61.8 µs | — | — |

**Throughput equivalents (1 MiB):**
- xxh128: ~43 GiB/s (random), ~47 GiB/s (zeros)
- blake3: ~4.0 GiB/s (random)

> xxh128 is ~11× faster than blake3 at 1 MiB. Chosen as primary chunk hash.

---

## 3. Chunker Throughput (criterion, sequential)

| Size | Target 16 KiB | Target 64 KiB | Target 256 KiB |
|------|--------------|--------------|---------------|
| 1 MiB | 609 µs | 609 µs | 574 µs |
| 16 MiB | 9.77 ms | 9.04 ms | 8.89 ms |
| 256 MiB | 153 ms | — | — |

> Chunker throughput scales linearly with input size; overhead is dominated by rolling hash + boundary scan.

---

## 4. Transport Throughput (manual, 64 MiB × 5 samples, loopback)

| Transport | Throughput | Relative | Notes |
|-----------|-----------|----------|-------|
| **TCP** | **2 700 MB/s** (21.6 Gbps) | 1.00× | Raw socket, no encryption |
| **TLS** | **1 941 MB/s** (15.5 Gbps) | 0.72× | rustls + ring, per-packet crypto |
| **QUIC** | **415 MB/s** (3.32 Gbps) | 0.15× | quinn + UDP, per-packet AEAD + header overhead |

> QUIC is 6.5× slower than TCP on loopback due to per-packet encryption (AEAD), UDP framing overhead, and single-stream serialization. On real networks with packet loss the gap narrows — QUIC's built-in FEC and connection migration can outperform TCP+TLS under loss.

---

## 5. Key Takeaways

1. **Removed zlib** — eliminated 9–10 MiB/s bottleneck. lz4 level 1 is the default: 16 GiB/s random, 477 MiB/s text.
2. **QUIC works reliably** — 415 MB/s loopback, all 145 library tests pass.
3. **Default choices validated:**
   - Chunk hash: **xxh128** (43 GiB/s, 11× blake3)
   - Compression: **lz4 level 1** (16 GiB/s random, 477 MiB/s text)
   - Transport: **TCP default** (2.7 GB/s), **TLS** for encrypted links, **QUIC** for lossy/mobile
4. **Next optimisation targets:**
   - QUIC: increase MTU to 65535 on loopback, tune quinn `TransportConfig` (idle timeout, crypto buffers), enable GSO/GRO
   - zstd text speed: larger blocks (4 MiB+) improve ratio and throughput
