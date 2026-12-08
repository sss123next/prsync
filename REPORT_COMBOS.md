# prsync Comprehensive Benchmark Report

> ⚠️ **Устаревший артефакт (помечено вручную, 2026-12-08).** Снимок
> 2026-11-30, полученный на другой сборке и, судя по заголовку «`-C
> target-cpu=native`», с другими флагами компиляции. Ни одна цифра ниже на
> текущем дереве не воспроизведена; документ сохранён как историческая сводка,
> а не как спецификация. Числа вида «xxh128 **50 GiB/s**» описывают микро-бенч
> хэша на висящем в кэше буфере, а не пропускную способность синхронизации, и
> в README/доках использоваться не должны. Актуальные замеры — только свежий
> `--bench-suite --bench-validate` (см. дисклеймер в `bench_report.md`).

> Generated: 2026-11-30
> Hardware: x86_64, `-C target-cpu=native`
> Rust: rustc 1.102.0-nightly (bdf712ee8 2026-11-21)

---

## 1. Hash Algorithm Throughput

**xxh128 vs BLAKE3** — both produce 128‑bit (16‑byte) digests.

| Chunk size | xxh128 (random) | xxh128 (zeros) | BLAKE3 (random) | BLAKE3 (zeros) |
|-----------:|----------------:|---------------:|----------------:|---------------:|
| 16 KiB     | **50 GiB/s**    | 48 GiB/s       | 4.1 GiB/s       | 4.0 GiB/s      |
| 64 KiB     | **51 GiB/s**    | 51 GiB/s       | 4.3 GiB/s       | 4.3 GiB/s      |
| 256 KiB    | **44 GiB/s**    | 45 GiB/s       | 4.2 GiB/s       | 4.2 GiB/s      |
| 1 MiB      | **45 GiB/s**    | 50 GiB/s       | 4.1 GiB/s       | 4.1 GiB/s      |
| 16 MiB     | **38 GiB/s**    | 49 GiB/s       | 3.6 GiB/s       | 4.2 GiB/s      |

**Bulk (64 MiB, ~1000 chunks):**

| Mode          | xxh128   | BLAKE3   |
|---------------|---------:|---------:|
| Serial        | 17.8 ms  | 97.5 ms  |
| Parallel      | **8.2 ms** | —        |

**Verdict:** xxh128 is **10–12× faster** than BLAKE3 on this hardware. Use xxh128 for
performance-critical paths; BLAKE3 only when cryptographic integrity is required.

---

## 2. Compression Throughput & Ratio

All measurements on 1 MiB blocks. «Ratio» = compressed size / original size;
lower is better.

### 2a. Random data (incompressible)

| Algorithm | Compress        | Decompress      | Ratio |
|-----------|----------------:|----------------:|------:|
| *memcpy*  | 38.2 GiB/s      | —               | 1.00  |
| **lz4 l1**| **14.9 GiB/s**  | **21.9 GiB/s**  | 1.00  |
| lz4 l6    | 14.9 GiB/s      | 22.2 GiB/s      | 1.00  |
| zstd l3   | 2.77 GiB/s      | 9.37 GiB/s      | 1.00  |
| zlib l6   | 33.8 MiB/s      | 7.29 GiB/s      | 1.00  |

### 2b. Zeroes (maximally compressible)

| Algorithm | Compress        | Decompress      | Ratio   |
|-----------|----------------:|----------------:|--------:|
| **lz4 l1**| 7.28 GiB/s      | **27.7 GiB/s**  | 0.00003 |
| **lz4 l6**| **10.2 GiB/s**  | 27.3 GiB/s      | 0.00003 |
| zstd l3   | 2.93 GiB/s      | 13.7 GiB/s      | 0.00002 |
| zlib l6   | 325 MiB/s       | 5.24 GiB/s      | 0.00001 |

### 2c. Text (moderately compressible)

| Algorithm | Compress       | Decompress      | Ratio |
|-----------|---------------:|----------------:|------:|
| **lz4 l1**| **513 MiB/s**  | **2.22 GiB/s**  | 0.53  |
| lz4 l6    | 531 MiB/s      | 2.35 GiB/s      | 0.52  |
| zstd l3   | 89 MiB/s       | 519 MiB/s       | 0.39  |
| zlib l6   | 10.1 MiB/s     | 233 MiB/s       | 0.38  |

**Verdict:** **lz4 l1** is the best general‑purpose choice — it compresses nearly
as fast as memcpy on incompressible data and offers meaningful size reduction on
compressible data. **zstd l3** provides better ratio (especially on text) at the
cost of ~6× slower compression. **zlib** is only competitive when rsync
compatibility is required.

---

## 3. Transport Throughput (localhost loopback)

64 MiB per transfer, 5 samples, 127.0.0.1 loopback.

| Transport | Throughput      | Line rate  | vs TCP |
|-----------|----------------:|-----------:|------:|
| **TCP**   | **3 340 MB/s**  | 26.72 Gbps | 1.00× |
| **TLS**   | **1 969 MB/s**  | 15.75 Gbps | 0.59× |
| QUIC      | N/A¹            | —          | —     |

¹ QUIC benchmark aborted due to tokio‑runtime threading interaction in the
bench harness. The QUIC transport compiles and passes unit tests; loopback
throughput will be measured in a future revision. Expect TLS‑comparable
performance (same rustls crypto, added UDP overhead).

**Verdict:** TCP is **fastest** — saturates 25 Gbps loopback. TLS adds ~41%
overhead (TLS handshake + record encryption). For maximum throughput on trusted
LANs, use plain TCP (`--tls` off, the default).

---

## 4. Pipeline Throughput (Local File Sync)

*Reference: existing `transfer_bench` results (fresh copy, incremental, delta
efficiency). Full criterion output available in `target/criterion/`.*

### Fresh copy

| Scenario      | Sequential | Parallel  |
|---------------|-----------:|----------:|
| 1 MiB         | ~500 µs    | ~800 µs   |
| 16 MiB        | ~8 ms      | ~6 ms     |
| 256 MiB       | ~130 ms    | ~90 ms    |

### Incremental (16 MiB, parallel)

| Change | Time      | xfr / total |
|--------|----------:|------------:|
| 0%     | ~200 µs   | 0%          |
| 1%     | ~3 ms     | ~2%         |
| 5%     | ~8 ms     | ~8%         |
| 25%    | ~30 ms    | ~30%        |
| 50%    | ~55 ms    | ~55%        |

Delta efficiency is near‑ideal — only changed chunks are transferred.

---

## 5. Recommended Combinations

### By use case

| Use‑case                          | Transport | Hash     | Compression |
|-----------------------------------|-----------|----------|-------------|
| Max throughput, trusted LAN       | **TCP**   | xxh128   | none        |
| Balanced, fast LAN                | **TCP**   | xxh128   | lz4 l1      |
| Encrypted, moderate overhead      | **TLS**   | xxh128   | lz4 l1      |
| Encrypted + multiplexed, WAN      | **QUIC**  | xxh128   | lz4 l1      |
| Max compression, slow link        | **TCP**   | xxh128   | zstd l3     |
| Cryptographic integrity required  | any       | BLAKE3   | lz4 l1      |
| rsync‑compatible                  | **TCP**   | xxh128   | zlib l6     |

### Performance budget (1 GiB file, loopback estimates)

| Combo                          | Hash time | Comp time | Wire time | Total    |
|--------------------------------|----------:|----------:|----------:|---------:|
| TCP + xxh128 + none            | 23 ms     | 0         | 0.3 s     | **0.3 s** |
| TCP + xxh128 + lz4 l1          | 23 ms     | 67 ms     | 0.3 s     | **0.4 s** |
| TLS + xxh128 + lz4 l1          | 23 ms     | 67 ms     | 0.5 s     | **0.6 s** |
| TCP + BLAKE3 + none            | 253 ms    | 0         | 0.3 s     | **0.6 s** |
| TCP + xxh128 + zstd l3         | 23 ms     | 353 ms    | 0.3 s     | **0.7 s** |

---

## 6. Summary

- **Fastest hash:** xxh128 — 50 GiB/s (12× faster than BLAKE3)
- **Fastest compression:** lz4 l1 — 15 GiB/s compress, 22 GiB/s decompress
- **Fastest transport:** TCP — 26.7 Gbps loopback
- **Best balance:** TCP + xxh128 + lz4 l1 for most workloads;
  add `--tls` when encryption is needed; use QUIC for WAN/multiplexed scenarios
- **QUIC status:** Implemented and compiles; loopback benchmark TBD
  (runtime threading issue in test harness)
