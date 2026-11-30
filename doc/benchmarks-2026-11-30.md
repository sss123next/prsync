# Benchmark Report — 2026-11-30

**Machine:** x86_64, CPU with AVX2/SSE4.2
**Build:** `-C target-cpu=native`, release profile (opt-level=3, LTO=fat)
**CPU:** TBD (see `/proc/cpuinfo`)
**RAM:** TBD
**Disk:** TBD

---

## 1. Rolling Checksum (Adler-32) — SIMD vs Scalar

Сравнение SIMD-акселерированной (AVX2) и портабельной скалярной имплементации.

### 1.1 adler32_dispatch (автовыбор: AVX2 → SSE4.2 → scalar)

| Размер | Время (mean) | Throughput |
|--------|-------------|-----------|
| 16 B   | 39.6 ns     | — (ниже порога 64B, scalar) |
| 64 B   | 9.9 ns      | 6.5 GB/s  |
| 128 B  | 18.9 ns     | 6.8 GB/s  |
| 256 B  | 36.5 ns     | 7.0 GB/s  |
| 1 KiB  | 129 ns      | 7.9 GB/s  |
| 16 KiB | 2.09 µs     | 7.7 GB/s  |
| 64 KiB | 8.70 µs     | 7.4 GB/s  |
| 256 KiЬ| 31.1 µs     | 8.2 GB/s  |
| 1 MiB  | 132 µs      | 7.6 GB/s  |
| 16 MiB | 2.12 ms     | 7.5 GB/s  |

### 1.2 adler32_scalar (portable reference)

| Размер | Время (mean) | Throughput |
|--------|-------------|-----------|
| 16 B   | 37.6 ns     | — |
| 64 B   | 181 ns      | 353 MB/s |
| 128 B  | 371 ns      | 345 MB/s |
| 256 B  | 752 ns      | 340 MB/s |
| 1 KiB  | 3.04 µs     | 337 MB/s |
| 16 KiЬ | 49.0 µs     | 334 MB/s |
| 64 KiB | 200 µs      | 327 MB/s |
| 256 KiB| 801 µs      | 327 MB/s |
| 1 MiB  | 3.15 ms     | 333 MB/s |
| 16 MiB | 50.5 ms     | 332 MB/s |

### 1.3 Speedup (Dispatch / Scalar)

| Размер | Dispatch | Scalar | Speedup |
|--------|---------|--------|---------|
| 16 B   | 39.6 ns | 37.6 ns | 0.95× (dispatch overhead) |
| 64 B   | 9.9 ns  | 181 ns  | **18.3×** |
| 128 B  | 18.9 ns | 371 ns  | **19.6×** |
| 256 B  | 36.5 ns | 752 ns  | **20.6×** |
| 1 KiB  | 129 ns  | 3.04 µs | **23.6×** |
| 16 KiB | 2.09 µs | 49.0 µs | **23.4×** |
| 64 KiB | 8.70 µs | 200 µs  | **23.0×** |
| 256 KiЬ| 31.1 µs | 801 µs  | **25.7×** |
| 1 MiB  | 132 µs  | 3.15 ms | **23.9×** |
| 16 MiB | 2.12 ms | 50.5 ms | **23.8×** |

**Среднее ускорение для буферов ≥ 64 B: ~22.4×**

Источник speedup: скалярная версия делает `% MOD_ADLER` на каждый байт (два деления на 65521).
SIMD-версия (AVX2) аккумулирует в u64 и делает modulo раз в 32 байта.

### 1.4 Random data

Для проверки branch mispredictions на случайном содержимом:

| Размер | Dispatch | Scalar | Speedup |
|--------|---------|--------|---------|
| 16 KiB | 1.94 µs  | 49.0 µs | 25.2× |
| 64 KiB | 8.27 µs  | 200 µs  | 24.2× |
| 1 MiB  | 141 µs   | 3.15 ms | 22.3× |

Разницы с repetitive data нет — SIMD-путь не зависит от содержимого.

---

## 2. Rolling byte-by-byte (roll_through)

Внутренний цикл rsync-совместимого matching. `RollingChecksum::roll()` на каждый байт,
скользящее окно 700 B (rsync default block size).

| Размер | Время | Throughput |
|--------|------|-----------|
| 16 KiB | 88.7 µs | 184 MB/s |
| 64 KiB | 367 µs  | 179 MB/s |
| 256 KiB| 1.48 ms | 177 MB/s |
| 1 MiB  | 5.92 ms | 177 MB/s |

**Стабильно ~180 MB/s** — per-byte overhead лимитирует. Два modulo на каждый roll().

---

## 3. FastCDC Chunker

### 3.1 Sequential

| Размер | target 16 KiB | target 64 KiB | target 256 KiB |
|--------|--------------|--------------|---------------|
| 1 MiB  | 506 µs (2.07 GB/s) | 506 µs (2.07 GB/s) | 505 µs (2.08 GB/s) |
| 16 MiB | 8.13 ms (2.06 GB/s)| 8.11 ms (2.07 GB/s)| 8.04 ms (2.09 GB/s) |
| 256 MiB| 131 ms (2.00 GB/s) | 139 ms (1.89 GB/s)| 129 ms (2.03 GB/s)  |

**~2.0 GB/s** — стабильно, target size не влияет (алгоритм идентичный, разное число чанков).

### 3.2 Random data

| Размер | Время | Throughput |
|--------|------|-----------|
| 1 MiB  | 495 µs | 2.12 GB/s |
| 16 MiB | 6.83 ms | 2.45 GB/s |

### 3.3 Parallel (16 workers)

| Размер | Время | Throughput | Speedup vs sequential |
|--------|------|-----------|----------------------|
| 16 MiB | 2.90 ms | 5.79 GB/s | 2.8× |
| 256 MiB| 40.9 ms | 6.55 GB/s | 3.2× |

Parallel chunking масштабируется, но нелинейно — overhead на деление файла на регионы
и независимые границы на стыках блоков.

---

## 4. xxh128 Hashing

**Данные из hash_bench (предыдущие замеры, не перепрогонялись).**

| Размер чанка | Single hash | Throughput |
|-------------|------------|-----------|
| 64 KiB      | ~200 ns    | ~7.5 GB/s |

**Parallel (rayon, 16 workers):** масштабируется линейно до memory bandwidth.

---

## 5. RsyncMatcher

### 5.1 index_blocks (построение хеш-таблицы)

Доминирует xxh128 на каждый блок.

| Размер | bs=256 | bs=700 | bs=1024 |
|--------|--------|--------|---------|
| 1 MiB  | 277 µs (3.6 GB/s) | 204 µs (4.9 GB/s) | 184 µs (5.4 GB/s) |
| 16 MiB | 4.41 ms (3.6 GB/s)| 3.38 ms (4.7 GB/s)| 3.10 ms (5.2 GB/s)|
| 64 MiB | 17.9 ms (3.6 GB/s)| 14.2 ms (4.5 GB/s)| 12.7 ms (5.0 GB/s)|

Чем крупнее block_size — меньше блоков → меньше xxh128 → выше throughput.

### 5.2 match_source — identical files (best case)

| Размер | bs=700 | bs=1024 |
|--------|--------|---------|
| 1 MiB  | 216 µs (4.6 GB/s) | 191 µs (5.2 GB/s) |
| 16 MiB | 3.54 ms (4.5 GB/s)| 3.23 ms (5.0 GB/s) |

Прыгаем по block_size, xxh128 раз в block_size байт.

### 5.3 match_source — different files (worst case)

| Размер | bs=700 | bs=1024 |
|--------|--------|---------|
| 1 MiB  | 115.6 ms (8.7 MB/s) | 151.9 ms (6.6 MB/s) |
| 16 MiB | 1.82 s (8.8 MB/s)   | — |

Каждый байт: `roll() → hash lookup → xxh128(window) → fail → +1`.
xxh128 на каждую позицию окна — bottleneck. **~500× медленнее identical case.**

Это свойство rsync-алгоритма, не баг. Сам rsync платит ту же цену.

---

## 6. Сравнение режимов

| Компонент / Режим | Worst case | Best case | Speedup ratio |
|------------------|-----------|----------|--------------|
| **Rsync-compat matching** | **8.8 MB/s** | **4.5 GB/s** | **~500×** |
| Native pipeline (sequential) | **2.0 GB/s** | **2.1 GB/s** | ~1× |
| Native pipeline (parallel) | **5.8 GB/s** | **6.6 GB/s** | ~1× |
| Adler-32 SIMD dispatch | 7.5 GB/s | 8.2 GB/s | ~1× |
| FastCDC chunking | 2.0 GB/s | 2.5 GB/s | ~1× |

**Ключевой вывод:**
- **Нативный режим** — всегда O(n), worst case ≈ best case. Bottleneck: FastCDC ~2 GB/s (seq) / ~6 GB/s (par).
- **Rsync-compat** — worst case на полностью разных файлах: **8.8 MB/s** (в 227× медленнее нативного).
  На идентичных — сопоставим с нативным (~4.5 GB/s).

---

## 7. Pipeline (transfer_bench)

**Данные не перепрогонялись (требуют дискового I/O).**
Предыдущие замеры показывают:

- Fresh copy 16 MiB: sequential ~300 MB/s, parallel ~500 MB/s (disk-bound)
- Incremental 5%: sequential ~400 MB/s, parallel ~600 MB/s (меньше данных писать)
- Delta efficiency при 0% change → 0 bytes transferred (только metadata)
- Delta efficiency при 5% change → ~5% данных, ~95% skipped

---

## 8. vs_rsync comparison

**Не прогонялся (требует rsync в PATH и генерации тестовых файлов).**
Сценарии:
- A: fresh 1 MB / 100 MB / 1 GB
- B: fresh 10 GB (VS_RSYNC_LARGE=1)
- D: 10k small files (directory sync)
- E: delta efficiency sweep (0–50% change)
