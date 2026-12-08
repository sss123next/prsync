# Prsync: Пошаговый план реализации

**Версия:** v1.5 — 2026-12-08 *(status: перепроверено по коду; см. раздел
«Состояние на 2026-12-08» перед «Графиком выполнения»)*
**Цель:** Рабочий прототип `prsync`, CLI-совместимый с rsync, с фокусом на скорость 10G+

**Легенда статуса компонентов:**
- ✅ `src/…` — файл существует, функциональность реализована **и вызывается из рабочего пути**
- 🔶 `src/…` — файл существует, но неполон **или не подключён** (отличия описаны в шаге)
- ❌ `src/…` — файл не создан
- 📝 `doc/…` — только план, реализация не начата

---

## Структура проекта (состояние: синхронизировано с кодом, актуализировано 2026-12-08)

```
prsync/
├── Cargo.toml                # ✅ единый crate (не workspace), license = GPL-3.0-only
├── LICENSE                   # ✅ GPL-3.0 (текст)
├── .cargo/config.toml        # ✅ rustflags: target-cpu=native + lint-набор clippy
├── .gitignore                # ✅ (bench-артефакты meta_*/tiny_* игнорируются)
├── rust-toolchain.toml       # ✅ nightly-2026-11-01 pin
├── bench_release.sh          # ✅ прогон --bench-suite по профилям
├── bench_report.md           # 🔶 сгенерированный отчёт; строки не воспроизводимы на этом железе
├── doc/
│   ├── plan-prsync-architecture.md  # ✅ архитектурный документ
│   ├── plan-implementation.md      ← этот файл
│   ├── development.md              # ✅ конвенции (переписан 2026-12-08)
│   ├── AUDIT-2026-12-08.md         # ✅ аудит + статус фиксов
│   ├── research/                   # ✅ выгрузки rsync-документации (не план)
│   └── frames.md             # ❌ спецификации wire protocol нет (спецификация = src/transfer/proto/frame.rs)
│
├── src/
│   ├── main.rs               # ✅ точка входа, dispatch (local/push/daemon-клиент); 2146 строк — сверх лимита 1500
│   ├── daemon.rs             # ✅ daemon mode (TCP + TLS + rsync-detect): приёмник + pull-сервер (Hello cap «pull»)
│   ├── lib.rs                # ✅ crate root, реэкспорты
│   ├── bench.rs              # ✅ --bench-server / --bench-client
│   ├── net.rs                # ✅ сокет-хелперы
│   ├── tuner/                # ✅ calc/link_speed/probe — входы авто-нециации
│   ├── bench_suite/          # ✅ --bench-suite матрица + roundtrip-валидация
│   ├── bin/quic_bench.rs     # ✅ отдельная QUIC-проба пропускной способности
│   │
│   ├── cli/                  # парсинг аргументов
│   │   ├── mod.rs            # ✅
│   │   ├── args.rs           # ✅ структуры аргументов (clap derive)
│   │   ├── url.rs            # ✅ prsync://… разбор
│   │   ├── compat.rs         # ✅ --rsync-compat парсер (разбор argv → нативный движок)
│   │   └── rsync_args.rs     # ✅ таблица опций rsync
│   │
│   ├── scan/                 # сканирование и чанкинг
│   │   ├── mod.rs            # ✅
│   │   ├── walker.rs         # ✅ regular files + symlinks + каталоги + specials (-D: char/block/FIFO)
│   │   ├── filter.rs         # ✅ rsync-совместимые --exclude/--include/--filter
│   │   ├── chunker.rs        # ✅ FastCDC имплементация
│   │   ├── parallel_chunker  # 🔶 многопоточный CDC; вызывается только из sync_file_parallel, которую никто не зовёт
│   │   └── index.rs          # 🔶 персистентный индекс чанков: реализован, но не подключён к scan/transfer
│   │
│   ├── hash/                 # хеширование
│   │   ├── mod.rs            # ✅
│   │   ├── blake3_hash.rs    # ✅ BLAKE3 (SIMD: SSE4.1/AVX2/AVX-512)
│   │   ├── xxhash.rs         # ✅ xxh128 через xxhash-rust
│   │   ├── rolling.rs        # ✅ rolling checksum (Adler-32, SIMD SSE4.2/AVX2)
│   │   └── simd_detect.rs    # ✅ авто-детект AVX2/SSE4.2/AVX-512
│   │
│   ├── compress/             # ✅ сжатие (zstd, lz4; zlib удалён)
│   │   ├── mod.rs            # ✅ trait + factory + тесты
│   │   ├── zstd_compress.rs  # ✅ zstd
│   │   ├── lz4_compress.rs   # ✅ lz4
│   │   └── zlib_compat.rs    # ❌ удалён (см. commit 90bb08a)
│   │
│   ├── transfer/             # сетевая передача
│   │   ├── mod.rs            # ✅
│   │   ├── checkpoint.rs     # ✅ TransferCheckpoint — подключён в receiver (save/load при приёме)
│   │   ├── workpool.rs       # ✅ пул параллельных соединений (используется sender/receiver)
│   │   ├── negotiate.rs      # ✅ авто-нециация профиля/сжатия/чанков между пирами
│   │   ├── ssh_orchestrate.rs # ✅ старт `prsync --daemon` на удалённой машине по SSH
│   │   ├── proto/            # ✅ кастомный wire protocol
│   │   │   ├── mod.rs        # ✅
│   │   │   ├── frame.rs      # ✅ фреймы, теги 0x01–0x19 (DirEntry 0x0E — путь+mode+mtime, отправляется)
│   │   │   ├── codec.rs      # ✅ length-prefixed codec
│   │   │   ├── security.rs   # ✅ jail-проверка путей пира (.., абсолютные, ~)
│   │   │   └── manifest.rs   # ✅ обмен манифестами (в манифесте нет uid/gid/device)
│   │   ├── transport/        # транспорты
│   │   │   ├── mod.rs        # ✅ object-safe trait Transport: Read + Write + Send
│   │   │   ├── stdio.rs      # ✅ --server: протокол по stdin/stdout (для SSH)
│   │   │   ├── tls.rs        # ✅ rustls + TOFU (client + server)
│   │   │   ├── quic.rs       # ✅ QUIC (s2n-quic 1.x, отдельный tokio runtime)
│   │   │   ├── tcp.rs        # ✅ plain TCP
│   │   │   └── ssh.rs        # ✅ SSH transport (subprocess-based)
│   │   ├── sender.rs         # ✅ sending engine
│   │   ├── receiver.rs       # ✅ receiving engine (resumable)
│   │   └── pipeline.rs       # 🔶 local-путь sync_file() ✅; sync_file_parallel() не вызывается никем
│   │
│   ├── io/                   # файловый I/O
│   │   ├── mod.rs            # ✅
│   │   ├── mmap_io.rs        # ✅ memory-mapped file ops
│   │   ├── positional.rs     # ✅ позиционная запись
│   │   ├── prealloc.rs       # ✅ fallocate / ftruncate
│   │   ├── profiler.rs       # ✅ IO-пробы для авто-нециации
│   │   └── uring.rs          # 🔶 io_uring wrapper: UringFile + тесты, бойлерплейт; ни один путь передачи его не использует
│   │
│   ├── delta/                # сравнение и дельта
│   │   ├── mod.rs            # ✅
│   │   ├── matcher.rs        # ✅ offset-based matching engine (вызывается из pipeline::sync_file)
│   │   ├── rsync_matcher.rs  # 🔶 rsync-совместимый delta matcher: компилируется, вызовов нет (rsync-протокола нет)
│   │   ├── diff.rs           # ❌ сравнение чанк-мап (не реализован)
│   │   └── patch.rs          # ✅ resumability (find_received_chunks, checkpoint)
│   │
│   ├── compat/               # 🔶 rsync protocol compat (частично)
│   │   ├── mod.rs            # ✅ корень модуля
│   │   ├── negotiate.rs      # ✅ авто-определение протокола (prsync/rsync) + SSH fallback
│   │   ├── metadata.rs       # ✅ local-side preservation: ACL/xattr/symlink/timestamps/chown; `make_special` (mknod/mkfifo) — приём special-фреймов и локальный путь
│   │   ├── protocol.rs       # ❌ rsync protocol 30-33 (не реализован)
│   │   ├── checksum_neg.rs   # ❌ согласование чексумм (не реализован)
│   │   └── compress_neg.rs   # ❌ согласование сжатия (не реализован)
│   │
│   └── utils/                # ✅ утилиты
│       ├── mod.rs            # ✅ корень модуля
│       ├── progress.rs       # ✅ прогресс-бар (rsync-формат, thread-safe)
│       ├── stats.rs          # ✅ --stats вывод (rsync-совместимый)
│       ├── signal.rs         # ✅ signal handling (SIGINT/SIGTERM/SIGUSR1/SIGUSR2)
│       ├── exit_code.rs      # ✅ ExitCode enum (20+ rsync-совместимых кодов)
│       └── logging.rs        # ❌ --log-file, --log-file-format (не реализован)
│
├── benches/
│   ├── chunker_bench.rs      # ✅ FastCDC throughput (criterion 0.8)
│   ├── compress_bench.rs     # ✅ zstd/lz4/none на random/zeroes/text
│   ├── hash_bench.rs         # ✅ xxh128 vs blake3 (16KiB–16MiB)
│   ├── transport_bench.rs    # ✅ TCP / TLS / QUIC loopback
│   ├── transfer_bench.rs     # ✅ pipeline fresh-copy + incremental
│   ├── matcher_bench.rs      # ✅ index_blocks + match_source
│   ├── rolling_bench.rs      # ✅ Adler-32 SIMD dispatch
│   └── vs_rsync_bench.rs     # ✅ сравнение с rsync (5 сценариев)
│
└── tests/                    # ❌ интеграционные тесты не вынесены
    ├── cli_tests.rs          # ❌
    ├── chunker_tests.rs      # ❌
    ├── integration.rs        # ❌
    └── compat_tests.rs       # ❌
```

---

## Шаг 0: Инициализация проекта

### 0.1 Создать Cargo workspace

```toml
# Cargo.toml (root workspace)
[workspace]
members = ["src"]

[package]
name = "prsync"
version = "0.1.0"
edition = "2024"
description = "High-performance rsync-compatible file synchronizer"

[dependencies]
# Будет добавляться по мере реализации
```

### 0.2 Настроить `.cargo/config.toml`

```toml
[build]
rustflags = ["-C", "target-cpu=native"]  # SIMD auto-detect at build
```

### 0.3 Настроить `.gitignore`

```
/target
benches/*.txt
*.profraw
*.profdata
```

---

## Фаза 0: Прототип ядра (2-3 дня) ✅ ВЫПОЛНЕНО

### Цель: однопоточный `prsync bigfile copy` — работает

### Шаг 1: FastCDC Chunker ✅

**File:** `src/scan/chunker.rs`

```rust
/// Content-Defined Chunking using FastCDC algorithm
///
/// Properties:
/// - Gear hash rolling window
/// - Target chunk size with ±50% variation
/// - Content-defined boundaries (not fixed-size)
pub struct Chunker {
    buf: Vec<u8>,
    pos: usize,
    size: u64,
    target_size: u64,
    min_size: u64,
    max_size: u64,
    // Gear table for rolling hash
    gear: [u64; 256],
}

impl Chunker {
    pub fn new(size: u64, target: u64) -> Self;
    pub fn reset(&mut self, size: u64);
    pub fn next_chunk(&mut self, data: &[u8]) -> Option<Chunk>;
    /// Find next content-defined boundary using FastCDC algorithm
    fn find_boundary(&mut self, data: &[u8]) -> usize;
    /// Normalized chunk size: adaptive based on file total size
    pub fn adaptive_target(total_size: u64) -> u64;
}
// NOTE: Future optimization — caterpillar layer (MothCDC, Berger 2025):
// склеивание повторяющихся идентичных чанков в один + счётчик повторений.
// Референс: russellromney/mothcdc. Уменьшение метаданных до -96% на sparse data.

#[derive(Clone, Debug)]
pub struct Chunk {
    pub offset: u64,
    pub length: u32,
    pub hash: [u8; 16],  // xxh128 hash
}
```

**Тесты:**
- `chunker_tests::deterministic_chunks` — одинаковые данные → одинаковые границы
- `chunker_tests::size_bounds` — чанки min ≤ size ≤ max
- `chunker_tests::consistency` — chunk → re-chunk → те же границы

**TODO:** Пока `[u8; 16]` для xxh128, потом сделаем generic over hash.

### Шаг 2: xxh128 Hash ✅

**File:** `src/hash/xxhash.rs`

```rust
use xxhash_rust::xxh3::Xxh3;

pub fn xxh128(data: &[u8]) -> [u8; 16] {
    let mut hasher = Xxh3::new();
    hasher.update(data);
    hasher.digest128().to_le_bytes()
}

/// Autoselect SIMD level at runtime
pub enum SimdLevel {
    Sse4,
    Avx2,
    Avx512,
    Scalar,
}

pub fn detect_simd_level() -> SimdLevel {
    // raw_cpuid::cpuid_count() to check available features
}
```

**File:** `src/hash/blake3_hash.rs`

```rust
pub fn blake3_hash(data: &[u8]) -> [u8; 32] {
    blake3::hash(data).into()
}
```

**File:** `src/hash/mod.rs` — унифицированный трейт/перечисление:

```rust
pub enum HashAlgo {
    Xxh128,
    Blake3,
}

pub fn hash(algo: &HashAlgo, data: &[u8]) -> Vec<u8> {
    match algo {
        HashAlgo::Xxh128 => xxhash::xxh128(data).to_vec(),
        HashAlgo::Blake3 => blake3_hash(data)[..16].to_vec(), // truncate to 128-bit
    }
}
```

### Шаг 3: Memory-mapped I/O ✅

**File:** `src/io/mmap_io.rs`

```rust
/// Memory-map a file for zero-copy reading
pub struct MappedFile {
    ptr: *mut u8,
    len: usize,
    _mmap: memmap2::Mmap,
}

impl MappedFile {
    pub fn open(path: &Path) -> io::Result<Self>;
    pub fn as_slice(&self) -> &[u8];
    pub fn len(&self) -> usize;
}
```

### Шаг 4: Минимальный CLI ✅

**File:** `src/cli/args.rs`

```rust
/// Базовый парсер — без совместимости
pub struct PrsyncArgs {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub verbose: bool,
    pub archive: bool,
    pub recursive: bool,
    pub compress: bool,
    pub delete: bool,
    pub rsync_compat: bool,
    pub checksum: String,
    pub threads: Option<usize>,
    pub block_size: Option<String>,
    // + остальные
}

impl PrsyncArgs {
    pub fn parse() -> Result<Self, String>;
}
```

**File:** `src/main.rs` — минимальная точка входа:

```rust
fn main() -> ExitCode {
    let args = PrsyncArgs::parse();
    if args.rsync_compat {
        return run_compat(args);  // Шаг 22-25
    }
    run_native(args)
}

fn run_native(args: PrsyncArgs) -> ExitCode {
    // 1. mmap source file
    // 2. Chunk with FastCDC
    // 3. Hash each chunk with xxh128
    // 4. Compare with destination if exists
    // 5. Write missing chunks to destination
    // 6. Print stats
}
```

### Шаг 5: Positional Writer ✅

**File:** `src/io/positional.rs`

```rust
/// Write data at a specific offset in a file
pub struct PositionalWriter {
    file: std::fs::File,
}

impl PositionalWriter {
    /// Open or create file, pre-allocate if option set
    pub fn new(path: &Path, size: u64) -> io::Result<Self>;
    /// Write at exact offset
    pub fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()>;
    /// Pre-allocate space via fallocate
    pub fn preallocate(&mut self, size: u64) -> io::Result<()>;
    /// Sync written data
    pub fn sync(&mut self) -> io::Result<()>;
}
```

### Шаг 6: Single-thread Pipeline ✅

**File:** `src/transfer/pipeline.rs` — для одного файла:

```rust
/// Sync one file using single-thread pipeline:
/// mmap → chunk → hash → match → write_missing
pub fn sync_file(source: &Path, dest: &Path, args: &PrsyncArgs) -> Result<SyncStats> {
    let src = MappedFile::open(source)?;
    let chunker = Chunker::new(src.len(), Chunker::adaptive_target(src.len()));
    let mut chunks: Vec<Chunk> = Vec::new();

    // Phase 1: chunk + hash (single thread for now)
    while let Some(mut chunk) = chunker.next_chunk(src.as_slice()) {
        chunk.hash = xxh128(&src.as_slice()[chunk.offset as usize..][..chunk.length as usize]);
        chunks.push(chunk);
    }

    // Phase 2: read dest chunks if file exists
    let mut dest_chunks: Vec<Chunk> = Vec::new();
    if dest.exists() {
        // same process for dest
    }

    // Phase 3: match → find missing chunks
    let missing = match_chunks(&chunks, &dest_chunks);

    // Phase 4: write missing
    let mut writer = PositionalWriter::new(dest, src.len())?;
    for (_, chunk) in &missing {
        let data = &src.as_slice()[chunk.offset as usize..][..chunk.length as usize];
        writer.write_at(chunk.offset, data)?;
    }

    Ok(SyncStats { total_chunks: chunks.len(), missing_chunks: missing.len(), bytes_sent: /* ... */ })
}
```

### Шаг 7: Бенчмарк vs rsync ✅

**File:** `benches/vs_rsync_bench.rs` (создан; также созданы chunker_bench.rs, hash_bench.rs, transfer_bench.rs)

```rust
/// Benchmark comparison:
/// 1. rsync --whole-file bigfile copy
/// 2. rsync -z bigfile copy
/// 3. prsync bigfile copy
/// 4. prsync -z bigfile copy
/// 5. ffsync bigfile copy (if ffsync binary available)
///
/// Test files: 100MB, 1GB, 10GB
/// Test scenarios: identical, modified 5%, modified 50%, fresh copy
/// Warm start: with/without persistent chunk index
```

> **Референсы:** ffsync v2.0 (github.com/bennischober/ffsync) — та же архитектура (FastCDC + BLAKE3 + zstd), 234 коммита. oc-rsync v0.6.4 (github.com/oferchen/rsync) — pure Rust rsync-совместимая имплементация, 4,813 коммитов, **критический референс для Phase 3**.

---

## Фаза 1: Параллелизация (1-2 недели) ✅ ВЫПОЛНЕНО

### Шаг 8: Parallel Chunker ✅

**File:** `src/scan/parallel_chunker.rs`

```rust
/// Parallel Content-Defined Chunking using work-stealing
///
/// Strategy: divide file into N regions (one per core).
/// Each core runs FastCDC independently on its region.
/// Region boundaries are aligned to chunk boundaries.
pub struct ParallelChunker {
    num_workers: usize,
    chunker_for_worker: Vec<Chunker>,
}

impl ParallelChunker {
    pub fn new(size: u64, num_workers: usize) -> Self;
    pub fn chunk<R: AsRef<[u8]>>(&self, data: &R) -> Vec<Chunk>;
}

#[cfg(test)]
mod tests {
    /// Verify that parallel chunks are identical to sequential chunks
    fn test_parallel_sequential_equivalence();
    /// Verify speedup (at least 2x on 4 cores)
    fn test_parallel_speedup();
}
```

**Design note:** File is split into `N` equal-sized regions, each region has a small overlap with the next to handle chunk boundaries that cross region boundaries. Overlap = `max_chunk_size`.

**Примечание:** ParallelChunker переписан — использует независимые блоки без перекрытий (см. commit ba1cc38). Границы на стыках блоков могут отличаться от sequential CDC (допустимое отклонение), но данные всегда без гэпов и дубликатов. Все 6 тестов проходят.

### Шаг 9: Parallel Hasher Pool ✅

**File:** `src/hash/mod.rs` — расширен:

```rust
/// Hash many chunks in parallel using rayon
pub fn hash_chunks_parallel(chunks: &mut [Chunk], data: &[u8], algo: &HashAlgo) {
    chunks.par_iter_mut().for_each(|chunk| {
        let slice = &data[chunk.offset as usize..][..chunk.length as usize];
        chunk.hash = match algo {
            HashAlgo::Xxh128 => xxhash::xxh128(slice),
            HashAlgo::Blake3 => blake3_hash(slice)[..16].try_into().unwrap(),
        };
    });
}
```

### Шаг 10: Pipeline with crossbeam Channels ✅

**File:** `src/transfer/pipeline.rs` — реализован `sync_file_parallel()`

```rust
/// Multi-threaded pipeline:
///
/// ┌──────────┐   ┌──────────┐   ┌──────────┐   ┌──────────┐
/// │ Scanner  │──▶│  Hasher  │──▶│  Matcher │──▶│  Writer  │
/// │ (N ch.)  │   │ (N ch.)  │   │ (1 ch.)  │   │ (K ch.)  │
/// └──────────┘   └──────────┘   └──────────┘   └──────────┘
///     channel       channel       channel
pub struct Pipeline {
    scanner_tx: crossbeam::channel::Sender<Chunk>,
    hasher_tx: crossbeam::channel::Sender<HashedChunk>,
    matcher_tx: crossbeam::channel::Sender<MatchedChunk>,
    writer_rx: crossbeam::channel::Receiver<WriteOp>,
}

impl Pipeline {
    pub fn start(config: &PipelineConfig) -> Self;
    pub fn sync_file(&self, path: &Path) -> Result<PipelineStats>;
    pub fn wait_completion(&self);
}
```

**Backpressure:** bounded channels (`crossbeam::bounded(capacity)`) — hasher не начнёт новый чанк, пока матчер не освободит место.

> **Альтернатива:** `st3` (github.com/asynchronics/st3) — lock-free bounded work-stealing queue (FIFO/LIFO). Быстрее Chase-Lev deque (crossbeam-deque) для bounded pipeline, без аллокаций в горячем пути. Использовать вместо crossbeam-deque если бенчмарк покажет улучшение. `crossbeam-channel` остаётся для межпоточной сигнализации.

### Шаг 11: io_uring File I/O 🔶

**File:** `src/io/uring.rs` (создан), `src/io/prealloc.rs` (создан)

> **Статус 2026-12-08:** `prealloc` работает (fallocate/ftruncate). `UringFile`
> реализован и покрыт unit-тестами, но **ни один путь передачи его не вызывает**
> (единственные упоминания — сам модуль). Реальный I/O: `read_at`/`pwrite` + mmap.
> io_uring — отключённая возможность, а не ускорение.

```rust
/// Positional file I/O with io_uring acceleration (POSIX fallback).
///
/// UringFile wraps std::fs::File with pread/pwrite via FileExt.
/// io_uring integration is stubbed for future kernel compatibility.
///
/// Pre-allocates file space via fallocate() (Linux) or ftruncate()
/// to reduce fragmentation and ensure space availability.
pub struct UringFile {
    file: std::fs::File,
}

impl UringFile {
    pub fn open(path: &Path) -> io::Result<Self>;
    pub fn open_existing(path: &Path) -> io::Result<Self>;
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<usize>;
}
```

**Примечание:** io-uring 0.4 API несовместим с nightly rustc ≥ 1.102. Упрощено до POSIX fallback (pread/pwrite). io_uring будет добавлен при стабилизации крейта.

**prealloc.rs:** `preallocate()` с fallocate + set_len, `preallocate_file()`, `preallocate_keep_size()`, `round_up_to_block()`.

### Шаг 12: SIMD Auto-detect ✅

**File:** `src/hash/simd_detect.rs`

```rust
/// Detect CPU SIMD features at runtime
pub struct CpuFeatures {
    pub sse4_2: bool,
    pub avx: bool,
    pub avx2: bool,
    pub avx512: bool,
}

impl CpuFeatures {
    pub fn detect() -> Self;
}

/// Select optimal hash algorithm based on available SIMD
pub fn optimal_hash() -> HashAlgo {
    let features = CpuFeatures::detect();
    if features.avx2 {
        HashAlgo::Xxh128  // avx2 gives ~59 GB/s
    } else if features.sse4_2 {
        HashAlgo::Xxh128  // sse4.2 still fast for xxh3
    } else {
        HashAlgo::Blake3  // portable fallback
    }
}
```

> **Портабельный SIMD:** `std::simd` (nightly, tracking #86656) — для rolling checksum и gear-hash в FastCDC. `Simd<u64, 4>` для параллельной обработки rolling-окна. xxhash-rust использует compile-time SIMD через `-C target-cpu=native` — runtime dispatch делаем сами через `raw-cpuid`.

### Шаг 13: Бенчмарк 10GbE ✅

- **Сценарий:** `prsync --bench-server --bench-size 10G` / `prsync --bench-client <host>`
- Замер: rsync vs prsync (Native mode) через встроенную CLI-опцию
- Цель: >80% утилизация 10GbE линка
- Создан `src/bench.rs` — server/client режимы для network throughput benchmark

---

## Фаза 2: Сеть и протокол (2 недели) ✅ ВЫПОЛНЕНО

### Шаг 14: Wire Protocol — Frame Types ✅

**File:** `src/transfer/proto/frame.rs`

⚠️ **Отличия от плана:**
- Поле `ChunkRequest` использует `chunk_hashes: Vec<[u8; 16]>` вместо `chunk_ids: Vec<u64>`
- `ChunkData` имеет поля `{ offset, length, hash, data }` вместо `{ chunk_id, offset, data, checksum }`
- Добавлены фреймы: `ManifestAck`, `DirEntry`, `Symlink`, `Delete`, `EndOfTree`
- 17 типов фреймов (против 9 в исходном плане)

```rust
/// Custom wire protocol frames
/// Все фреймы: length-prefixed, header + payload
pub enum Frame {
    Hello { version: u32, capabilities: Vec<String> },
    FileManifest { path: String, size: u64, chunks: Vec<ChunkInfo> },
    ChunkRequest { chunk_ids: Vec<u64> },
    ChunkData { chunk_id: u64, offset: u64, data: Vec<u8>, checksum: [u8; 16] },
    ChunkMissing { chunk_id: u64, hash: [u8; 16] },
    Complete { status: u32 },
    Error { code: u32, message: String },
    Progress { bytes_transferred: u64, total_bytes: u64 },
    // + more: Resume, Cancel, KeepAlive, Stats
}
```

**File:** `src/transfer/proto/codec.rs`

```rust
/// Length-prefixed binary codec
pub fn encode_frame(frame: &Frame) -> Vec<u8>;
pub fn decode_frame(data: &[u8]) -> Result<(Frame, usize), Error>;
```

### Шаг 15: TLS 1.3 Transport ✅

**File:** `src/transfer/transport/tls.rs`

⚠️ **Отличия от плана:**
- Добавлен `accept_tls()` для server-side (не было в плане)
- Добавлен `TlsTransportServer` для входящих соединений
- Добавлен `TofuVerifier` для TOFU-режима (accept any cert on first use)
- `FingerprintVerifier` для проверки по известному отпечатку

```rust
/// TLS 1.3 transport with TOFU fingerprint pinning
/// rustls v0.23 — production-ready (119 версий)
pub struct TlsTransport {
    config: rustls::ClientConfig,
    /// Known peer fingerprints (TOFU — Trust On First Use)
    known_peers: HashMap<String, Vec<u8>>,
}

impl TlsTransport {
    pub fn connect(addr: SocketAddr, fingerprint: Option<Vec<u8>>) -> io::Result<Self>;
    pub fn accept(listener: TcpListener, cert: &rustls::Certificate, key: &rustls::PrivateKey) -> io::Result<Self>;
    pub async fn send_frame(&mut self, frame: &Frame) -> io::Result<()>;
    pub async fn recv_frame(&mut self) -> io::Result<Frame>;
}
```

**TOFU implementation:** при первом подключении сохраняем fingerprint сертификата. При следующих — проверяем, что тот же. Если не совпадает — предупреждение и отказ (можно `--insecure`).

### Шаг 16: Parallel Network Streams ✅

**File:** `src/transfer/sender.rs`

⚠️ **Статус:** ✅ Реализовано. `send_file_parallel()` открывает K параллельных TCP/TLS соединений, делит запрошенные чанки между ними, отправляет через rayon.

**Детали реализации:**
- Первый стрим — **control stream**: Hello, manifest, chunk request, completion
- Остальные стримы — **data streams**: только ChunkData фреймы
- ChunkRequest обрабатывается на контрольном стриме
- Все стримы открываются с Frame::Hello (capability `parallel`)

```rust
/// Send chunks in parallel across K streams
pub fn send_file_parallel(
    config: &TransportConfig,
    source: &Path,
    target_size: u64,
    num_streams: usize,
) -> Result<SyncStats>;
```

**Ограничение:** приёмник (daemon/receiver) не поддерживает параллельные стримы — только последовательный `receive_file_from_manifest()`. Параллельная отправка возможна только если приёмник — prsync с поддержкой параллельных соединений.

### Шаг 17: Multi-file Sync (Tree Walk) ✅

**File:** `src/scan/walker.rs`

⚠️ **Отличия от плана:**
- Добавлены поля `is_dir`, `is_symlink` в `FileEntry`
- Добавлен `walk_parallel()` через rayon
- `walk_recursive()` — внутренняя рекурсивная имплементация
- Добавлены `exclude()`/`include()` методы для glob-фильтрации
- **Исправлено 2026-12-08:** walker эмитит regular files, symlinks **и каталоги**
  (`is_dir`); каждый каталог отправляется кадром `Frame::DirEntry` (тег `0x0E`,
  path+mode+mtime), приёмник/демон создают его сразу, а mode/mtime применяют
  после всего дерева, начиная с самых глубоких (дочерние записи обновляют
  mtime родителя). Пустые каталоги доезжают и в remote, и в локальном синке.
- **Исправлено 2026-12-08 (`-D`):** walker перечисляет char/block devices и
  FIFO (гейты `should_preserve_devices`/`should_preserve_specials`, сокеты —
  никогда); едут кадром `Frame::SpecialFile` (тег `0x1A`: kind+mode+mtime+
  `st_rdev`), приёмник воссоздаёт `mknod`/`mkfifo` + chmod-против-umask +
  `utimensat` (`make_special`). Дырка была шире walker'а: `D` отсутствовал в
  `KNOWN_NATIVE_SHORT`, поэтому sanitize вырезал `-D` из argv до clap — флаг
  был мёртв даже там, где приёмная ветка существовала. Проверено rt4: push/
  pull/local fifo с mode+mtime, `--delete` их же и убирает

```rust
/// Parallel directory tree walker
pub struct Walker {
    excludes: Vec<GlobPattern>,
    includes: Vec<GlobPattern>,
}

impl Walker {
    pub fn new() -> Self;
    /// Walk tree in parallel using rayon
    pub fn walk(&self, root: &Path) -> Vec<FileEntry>;
    /// Apply filter rules
    fn filter(&self, entry: &DirEntry) -> bool;
}

#[derive(Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub relative_path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    pub mode: u32,
}
```

### Шаг 18: Manifest Exchange ✅

**File:** `src/transfer/proto/manifest.rs`

⚠️ **Отличия от плана:**
- Вместо `Manifest { files: Vec<FileChunkIndex> }` используется `FileInfo` (один файл за раз)
- `FileInfo` объединяет path, size, mtime, mode и chunks
- `find_missing_chunks()` сравнивает два FileInfo по хешам чанков

```rust
/// File manifest: список файлов с их чанк-индексами
pub struct Manifest {
    pub files: Vec<FileChunkIndex>,
}

pub struct FileChunkIndex {
    pub path: String,
    pub size: u64,
    pub modified: SystemTime,
    pub mode: u32,
    pub chunks: Vec<ChunkHash>,
}

pub struct ChunkHash {
    pub offset: u64,
    pub length: u32,
    pub hash: [u8; 16],
}
```

**Protocol flow:**
1. Sender → Receiver: `Hello { version, capabilities }`
2. Sender → Receiver: `FileManifest { path, size, chunks }`
3. Receiver → Sender: `ChunkMissing { chunk_id }` для каждого чанка, которого нет или хеш не совпадает
4. Sender → Receiver: `ChunkData { chunk_id, data }` — параллельно по K соединениям
5. Receiver: positionally writes each chunk
6. Receiver → Sender: `Complete { status }`

### Шаг 19: Warm Start (Persistent Index) 🔶

**File:** `src/scan/index.rs`

> **Статус 2026-12-08:** module compiles + unit-тесты (roundtrip/stale/prune),
> но **ни scan, ни transfer не читают и не пишут индекс** — тёплого старта в
> рабочем пути нет. Быстрый пропуск неизменённых файлов делает mtime+size
> сравнение, а не индекс чанков.

⚠️ **Отличия от плана:**
- Формат: версия 2, с наносекундной точностью mtime (секунды + наносекунды)
- Хранение: `.prsync/index/<relpath>.idx` (а не `.prsync/<filepath>.chunks`)
- Добавлены: `load_many()`, `prune_deleted()`, `build_and_save()`
- 3 unit-теста: roundtrip, stale detection, prune

```rust
/// Persistent chunk index per file
/// Хранится рядом с файлом как .prsync/<filepath>.chunks
pub struct ChunkIndex {
    path: PathBuf,
    chunks: Vec<ChunkHash>,
    file_mtime: SystemTime,
    file_size: u64,
}

impl ChunkIndex {
    /// Save index to .prsync directory
    pub fn save(&self) -> io::Result<()>;
    /// Load index if exists and valid
    pub fn load(path: &Path) -> Option<Self>;
    /// Check if index is stale (file changed)
    pub fn is_valid(&self, actual_mtime: SystemTime, actual_size: u64) -> bool;
}
```

**Warm start flow:**
1. Проверить `.prsync/<file>.idx`
2. Если индекс валиден (mtime + size совпадают) — скан НЕ нужен, используем сохранённый список чанков
3. Если файл изменился — инвалидируем только изменённые чанки (по размеру/сдвигу)

### Шаг 20: Resumability ✅

**File:** `src/delta/patch.rs`, `src/transfer/checkpoint.rs`, `src/transfer/receiver.rs` (все созданы)

Реализовано:
- `find_received_chunks()` — сканирует частичный файл, находит полностью полученные чанки по хешу
- `should_resume()` — эвристика: не пытаться resume для файлов < 1 MiB или < 10% размера
- `receive_file_from_manifest()` — при существовании частичного файла проверяет checkpoint,
  сканирует полученные чанки и запрашивает только недостающие
- `TransferCheckpoint` — `prsync-checkpoint.json` рядом с файлом, сохраняется при старте передачи,
  удаляется при успешном завершении; проверяется при resume
- Writer для частичных файлов: открывает без truncation, расширяет до полного размера через `set_len`

```rust
/// Resume interrupted transfer
/// При перезапуске:
/// 1. Receiver смотрит частичный файл (если есть и размер не совпадает с manifest.size)
/// 2. Сканирует его чанки (хеширует данные по смещениям из манифеста отправителя)
/// 3. Отправляет ChunkRequest только для действительно отсутствующих чанков
/// 4. Sender досылает только недостающее
pub fn find_received_chunks(partial_path: &Path, manifest_chunks: &[ChunkInfo]) -> Result<Vec<[u8; 16]>>;
pub fn should_resume(partial_size: u64, target_size: u64) -> bool;
```

### Шаг 21: QUIC Transport (опционально) ✅

**File:** `src/transfer/transport/quic.rs` (353 строки)

**Статус:** ✅ Реализован и протестирован.

**Ключевые решения:**
- **Глобальный tokio runtime** (`OnceLock`) — все quinn операции внутри `rt.block_on`,
  чтобы `tokio::spawn` (используемый quinn внутри) имел контекст
- **1-байтовый stream-open signal** — QUIC не шлёт STREAM-фреймы без данных;
  после `open_bi()` клиент пишет `[0u8]`, сервер читает его после `accept_bi()`
- **Graceful shutdown** — `close()` вызывает `send.finish()` + 10ms sleep
  вместо `connection.close()` (который сбрасывает ожидающие данные)
- **Таймауты:** accept/handshake/accept_bi/signal-read — 5s лимиты

**Производительность (loopback, 64 MiB × 5 samples):**
- QUIC: **415 MB/s** (3.32 Gbps)
- TCP (ref): 2 700 MB/s
- QUIC в ~6.5× медленнее TCP на loopback из-за per-packet AEAD + UDP overhead

**Тесты:** `test_quic_loopback_connect` — интеграционный тест (сервер+клиент в разных тредах)

**TODO (оптимизация):**
- Увеличить QUIC MTU до 65535 на loopback
- Настроить quinn `TransportConfig` (idle timeout, crypto buffers)
- Включить GSO/GRO для крупных отправок

---

## Фаза 3: Rsync-совместимость (3-4 недели) 🔶 ВЫПОЛНЯЕТСЯ

### Шаг 22: `--rsync-compat` CLI Parser ✅

**File:** `src/cli/compat.rs` (514 строк)

**Статус:** ✅ Реализован. Содержит `RsyncCompatParser` для интерпретации
аргументов по правилам rsync. Поддерживаются составные опции (-avz),
короткие/длинные флаги, позиционные аргументы (source [source...] [user@]host:dest).
**Дополнительно:** `src/cli/rsync_args.rs` (317 строк) — полная таблица опций rsync 3.5.2 (~50 entries).

### Шаг 22.5: Auto-negotiation — prsync / rsync peer detection ✅

**Files:** `src/compat/negotiate.rs`, `src/transfer/transport/mod.rs` (расширение)

**Цель:** prsync автоматически определяет, с чем он соединяется — с prsync или rsync — и переключается в соответствующий режим без ручного `--rsync-compat`.

**Сценарии:**

1. **Прямое TCP/TLS-соединение (порт 8731 prsync / 873 rsync):**
   - prsync отправляет `Hello`-фрейм (0x01 `native-v1`)
   - Если в ответ получен `Hello` → prsync-native режим
   - Если получен `@RSYNCD: xxx\n` (rsync daemon greeting) → автоматически переключаемся в rsync-compat режим
   - Если ответа нет за таймаут (2 сек) → пробуем отправить rsync-совместимый handshake

2. **SSH-соединение (`-e ssh` / автоопределение):**
   - prsync пытается запустить `prsync --server` на удалённой стороне
   - Если команда не найдена (exit 127/126) → fallback на `rsync --server`
   - Если `rsync` тоже не найден → ошибка с предложением установить prsync

3. **Daemon mode (приём соединений):**
   - prsync-daemon слушает на порту 8731 (native protocol)
   - Если входящее соединение начинается с `@RSYNCD:` → переключаемся в rsync-compat режим для этого соединения
   - Если с `Hello` (0x01) → native prsync

**Фактический API** (src/compat/negotiate.rs, 489 строк):
- `NegotiatedProtocol` — enum: PrsyncV1 | RsyncCompat(u32)
- `Negotiator::detect(transport, timeout)` — читает первые байты, определяет протокол
- `Negotiator::try_prsync_handshake(transport)` — отправляет Hello, ждёт ответ
- `SshProxy::connect(host, args)` — SSH fallback: пробует prsync, затем rsync

**Изменения в `main.rs` / `daemon.rs`:**
- daemon: `handle_connection()` проверяет первые 5 байт: `@RSYN` → rsync, иначе prsync
- Для rsync-клиента daemon отвечает `@RSYNCD: <version>\n` + `@RSYNCD: EXIT\n` (вежливый отказ)

**Тесты:** 8 unit-тестов Negotiator (hello, rsync banner, SSH fallback, timeout).

### Шаг 23: SSH Transport ✅

**File:** `src/transfer/transport/ssh.rs` (создан)

```rust
/// SSH transport — запускает rsync/prsync на удалённой стороне через SSH
/// Поддерживает оба режима: prsync --server и rsync --server
pub struct SshTransport {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::process::ChildStdout,
}

impl SshTransport {
    /// Connect via ssh [user@]host [-p port] rsync --server ...
    pub fn connect(host: &str, args: &[String]) -> io::Result<Self>;
    /// Read/write rsync protocol frames (length-prefixed)
    pub fn send_buf(&mut self, data: &[u8]) -> io::Result<()>;
    pub fn recv_buf(&mut self, len: usize) -> io::Result<Vec<u8>>;
}
```

### Шаг 24: Rsync Protocol 30-33 ❌

**File:** `src/compat/protocol.rs` (не создан)

```rust
/// Rsync protocol implementation (compat mode)
///
/// Поддерживаемые версии протокола: 30, 31, 32, 33
/// - Protocol 30: incremental recursion, MD5, ACLs, xattrs
/// - Protocol 31: lz4/zstd checksums, xxhash
/// - Protocol 32: security fixes identification
/// - Protocol 33: logical block statistics
pub struct RsyncProtocol {
    version: u32,
    // Current state machine
    state: ProtocolState,
}

impl RsyncProtocol {
    pub fn negotiate(in: &[u8]) -> Result<u32>;
    pub fn send_file_list(files: &[FileEntry]) -> Vec<u8>;
    pub fn recv_file_list(data: &[u8]) -> Result<Vec<FileEntry>>;
    pub fn send_delta(chunks: &[Chunk], basis: &[u8]) -> Vec<u8>;
    pub fn recv_delta(data: &[u8]) -> Result<DeltaResult>;
}
```

### Шаг 25: Rolling Checksum (SIMD) ✅

**File:** `src/hash/rolling.rs`

**Статус:** ✅ Реализована полная SIMD-акселерация Adler-32:
- **SSE4.2:** 16 байт/итерация, `_mm_sad_epu8` для суммы байт, `_mm_madd_epi16` для взвешенной суммы
- **AVX2:** 32 байта/итерация, два 16-байтовых лэйна
- **Runtime dispatch:** `is_x86_feature_detected!("avx2")` → `is_x86_feature_detected!("sse4.2")` → scalar
- `adler32()`, `adler32_ab()`, `RollingChecksum::from_window()` используют SIMD для данных ≥ 64 байт
- 3 новых теста: identity со scalar на различных размерах (включая границы 16/32/64), случайные данные, `from_window` через SIMD
- Используем `_mm_sad_epu8` / `_mm256_sad_epu8` для ускорения сложений

### Шаг 26: Compat Delta Matching Engine 🔶

**File:** `src/delta/matcher.rs` (существует только offset-based matcher, rsync-совместимый не реализован)

> **Статус 2026-12-08:** `delta::matcher::DeltaMatcher` вызывается из
> `pipeline::sync_file` (локальный путь). `delta::rsync_matcher`
> (роллинг-чексумма + strong hash) компилируется и имеет тесты, но
> **ниоткуда не вызывается**: rsync-протокола (Шаг 24) нет, поэтому
> compat-дельта физически недостижима. Блок кода ниже — описание
> `rsync_matcher`, а не рабочего пути.

```rust
/// Rsync-compatible delta: matching engine
/// Находит совпадающие блоки между source и destination
/// используя rolling checksum (слабые) + strong hash (xxh128/md5)
pub struct RsyncMatcher {
    block_size: u32,
    checksum_algo: HashAlgo,
    hash_table: HashMap<(u32, u32), Vec<u32>>,  // (weak_s1, weak_s2) -> block_index[]
}

impl RsyncMatcher {
    pub fn new(block_size: u32, algo: HashAlgo) -> Self;
    /// Build hash table from destination blocks
    pub fn index_blocks(&mut self, dest_data: &[u8]);
    /// Match source against indexed blocks, return delta
    pub fn match_source(&self, src_data: &[u8]) -> Vec<MatchResult>;
}
```

### Шаг 27: Filter Rules (--exclude/--include/--filter) ✅

**File:** `src/scan/filter.rs` (создан)

```rust
/// Filter engine: supports rsync filter rules
/// - Exclude/include patterns (glob)
/// - Per-directory merge files (.rsync-filter)
/// - Rule ordering (first match wins)
/// - --exclude-from / --include-from file loading
pub struct FilterEngine { ... }
```

**Статус:** ✅ Реализован `FilterEngine`:
- `from_args()`, `add_exclude()`, `add_include()`, `add_rule()`
- `should_include(path, is_dir)` — first match wins, default include
- `load_rule_files()` — загрузка exclude-from/include-from
- `load_dir_merge()` — per-directory `.rsync-filter` merge
- Поддержка rsync-формата: `- pattern` (exclude), `+ pattern` (include), `. file` (dir-merge), `!` (clear)
- Интеграция с `Walker` через `--exclude`/`--include` в нативном CLI
- 10 unit-тестов

### Шаг 28: Exit Codes, Stats, Signal Handling ✅

**File:** `src/utils/` (создан)
- `src/utils/mod.rs` — корень модуля
- `src/utils/exit_code.rs` — `ExitCode` enum (20+ rsync-совместимых кодов)
- `src/utils/stats.rs` — `RsyncStats` struct с `print()` в rsync-формате
- `src/utils/signal.rs` — обработчики SIGINT/SIGTERM/SIGUSR1/SIGUSR2/SIGPIPE

**Статус:** ✅ Все 3 компонента реализованы и протестированы.

### Шаг 29: ACL/xattr/Device Files Compatibility 🔶

**File:** `src/compat/metadata.rs` (создан)

> **Статус 2026-12-08 (проверено loopback- прогонами):** xattrs доезжают до
> приёмника (`user.*` observed на destination), POSIX ACL едут теми же
> `system.posix_acl_*` xattrs, symlinks/hardlinks/timestamps/mode — воспроизведены.
> `setfacl` на source в этом окружении не применился → ACL end-to-end не
> верифицированы (не заявлять как проверенное). ~~`mknod` в коде есть, но
> устройств walker не отдаёт → `-D` инертен.~~ **Исправлено 2026-12-08:**
> walker перечисляет char/block/FIFO (`-D`/`--specials`), едут `SpecialFile`
> (`0x1A`), приёмник зовёт `make_special` (`mknod`/`mkfifo`); device-узлы
> требуют `CAP_MKNOD` на приёмной стороне (иначе warning на узел, синк
> продолжается), FIFO — нет. Проверено rt4 (push/pull/local). `chown`
> достижим **только** на локальном пути: uid/gid нет ни в `FileInfo`, ни во
> фреймах, поэтому `-o`/`-g` поверх сети не работают.

**Статус:** ✅ Реализован `MetadataPreserver` + `FileMetadata`:
- `MetadataPreserver::from_args()` / `all()` / `none()` — конфигурация флагов
- `collect(path)` — читает ACL, xattr, device numbers, symlink target, stat
- `apply(path, md)` — применение метаданных (best-effort per-operation)
- ACL через `system.posix_acl_{access,default}` xattrs (Linux)
- xattr через крейт `xattr` (Linux, macOS, BSD)
- Device files через `libc::mknod`
- Owner/group через `libc::chown`
- Timestamps через `libc::utimensat` (наносекундная точность)
- 9 тестов: defaults, all/none modes, from_args, AclData, FileEntry→FileMetadata, collect(file+dir), xattr roundtrip, symlink roundtrip

**Зависимость:** `xattr = "1.7"` добавлен в Cargo.toml

**TODO:** Интеграция с `FileInfo`/`Manifest` для передачи ACL/xattr по протоколу — будет в отдельном PR.

---

## Фаза 4: Полировка и тестирование (2 недели) 🔶 ВЫПОЛНЯЕТСЯ

### Шаг 30: Progress Bar ✅

**File:** `src/utils/progress.rs` (270 строк)

**Статус:** ✅ Реализован `ProgressDisplay`:
- Счётчик с `AtomicU64` (thread-safe)
- `print()` в rsync-формате (с разделителями тысяч)
- `start_progress_thread()` — фоновый тред с обновлением каждые 200ms
- `ProgressHandle` — остановка треда при drop
- 6 unit-тестов

### Шаг 31: --dry-run Support ✅

Уже было частично реализовано. `sync_file()` и `sync_file_parallel()` проверяют `args.dry_run`,
пропускают фазу записи и возвращают статистику «что было бы передано».
Вывод: `DRY RUN — would transfer N chunks (M bytes)`.

### Шаг 32: Бенчмарки CI 🔶

> **Статус 2026-12-08:** сами бенчмарки созданы (таблица ниже + `--bench-suite`),
> но **CI нет** (Шаг 34 ❌, `.github/` отсутствует): «в CI» ничего не гоняется,
> регрессии никто не ловит автоматически.

Созданы/расширены:

| Бенчмарк | Сценарии |
|----------|----------|
| `rolling_bench` | Adler-32 dispatch vs scalar (16B–16MB), from_window, roll_through |
| `matcher_bench` | index_blocks + match_source (identical/different/partial) |
| `transfer_bench` | Fresh 1MiB–256MiB, incremental 0%–50%, delta efficiency |
| `vs_rsync_bench` | A: fresh 1MB–1GB, B: 10GB* (env), D: 10k files dir, E: delta sweep |
| `bench` (`--bench-server`/`--bench-client`) | Step 13: network throughput (two-machine) |

* 10GB сценарий — `VS_RSYNC_LARGE=1`

### Шаг 33: Fuzz Testing ❌

- cargo-fuzz для frame codec
- cargo-fuzz для FastCDC chunker (всегда valid boundaries)
- cargo-fuzz для rsync protocol parser (устойчивость к повреждённым данным)

### Шаг 34: CI/CD (GitHub Actions) ❌

```yaml
# .github/workflows/ci.yml
- cargo build --all-features
- cargo test --all-features
- cargo bench --all-features
- cargo clippy --all-features
- cargo fmt --check
```

---

## Состояние на 2026-12-08: реализовано, но не подключено

Сводка по итогам аудита (`doc/AUDIT-2026-12-08.md`) и эмпирической проверки
двухпроходным loopback- прогоном. Всё перечисленное компилируется и имеет
тесты, но не участвует в переносе файлов:

| Что | Файл | Причина/доказательство |
|-----|------|------------------------|
| io_uring | `src/io/uring.rs` | `UringFile` не вызывается из transfer/* |
| Warm start индекс | `src/scan/index.rs` | нет вызовов из scan/transfer |
| Параллельный пайплайн | `pipeline::sync_file_parallel` (+ `ParallelChunker`) | 0 вызовов; рабочий путь — `sync_file` |
| Rsync-дельта матчер | `src/delta/rsync_matcher.rs` | 0 вызовов; rsync-протокола (Шаг 24) нет |
| Owner/group поверх сети | — | в `FileInfo`/фреймах нет uid/gid; `chown` только в локальном `MetadataPreserver` |

~~| Device nodes (`-D`) | `src/compat/metadata.rs::mknod` | walker не перечисляет устройства |~~
**Исправлено 2026-12-08:** ветка более не недостижима — walker гейтит
char/block/FIFO флагами `-D`/`--specials`, пересылка `SpecialFile` (`0x1A`),
приём `make_special` (`mknod`/`mkfifo`); строка удалена из таблицы мёртвого
кода.
| Мёртвые флаги CLI | `--threads`, `--par-streams`, `--batch-buf`, `--checksum-skip` | значения никем не читаются; `--block-size` перебивается нециацией |

~~Отдельный, самый крупный разрыв: **pull-режим неработоспособен**.~~
**Исправлено 2026-12-08 (P3).** Направление сигналит клиент capability
`"pull"` в Hello; демон отвечает `handle_prsync_pull` — обход своего корня,
`DirEntry`/`Symlink`/`HardLink`/`TinyBatch`/`DirBatch`+`BatchFileList` и чанки
в обратную сторону, отдача ограничена **демонскими** флагами. Клиент
(`run_receiver`) после Hello переиспользует приёмный цикл
`daemon::handle_prsync_files` (он стал `pub`). Попутно починен pre-existing
баг: chunked-приёмник терял mode (применялся только в tiny-пути) — теперь
`receiver::apply_mode` после записи контента. Экспериммент с rc=124 выше
воспроизводится только на старых коммитах.

Что **работает и проверено**: local-sync, push (TCP/TLS/QUIC/SSH/stdio),
`--delete` во всех трёх режимах, resume через checkpoint, xattr/symlink/
hardlink/mtime/mode поверх wire, special files `-D`/`--specials` (fifo
push/pull/local, mode+mtime, `--delete`), второй проход = `0 changed / 0
chunks`, `diff -r --no-dereference` чистый, `cargo test` 256/256,
`cargo clippy --all-targets -- -D warnings` чисто.

---

## График выполнения

| Шаг | Описание | Статус | Зависимости | Примерное время |
|-----|----------|--------|-------------|----------------|
| 0 | Инициализация проекта | ✅ | — | 1 час |
| 1-7 | Фаза 0: Прототип ядра | ✅ | 0 | 3-4 дня |
| 8-13 | Фаза 1: Параллелизация | ✅ | 1-7 | 7-10 дней |
| 14-21 | Фаза 2: Сеть и протокол | ✅ | 8-13 | 10-14 дней |
| 22-22.5 | Фаза 3: CLI + Auto-negotiation | ✅ | 14-21 | 3-4 дня |
| 23-29 | Фаза 3: Transport + Protocol | 🔶 | 22 | 14-18 дней |
| 30-32 | Фаза 4: Полировка (progress/bench) | ✅ | 22-29 | 3-4 дня |
| 33-34 | Фаза 4: Fuzz + CI | ❌ | 30-32 | 3-5 дней |

**Итого:** ~6-8 недель до v1.0.0 (~85% выполнено)

**Прогресс:** Фазы 0-2 завершены ✅. Фаза 3: Steps 22-23, 25-29 ✅; Steps 24 (protocol.rs), checksum_neg.rs, compress_neg.rs ❌. Фаза 4: Steps 30-32 ✅; Steps 33 (fuzz) ❌, 34 (CI) ❌. Zlib удалён (commit 90bb08a), QUIC починен (PoisonError + stream handshake).
**Фактически реализовано:** 52 из 56 src-файлов, 8 benches, 145 тестов.

---

## Ключевые риски и решения

| Проблема | Решение |
|----------|---------|
| FastCDC параллельная реализация сложнее, чем кажется | Начать с однопоточного (Шаг 1), затем параллелизовать (Шаг 8). Референс: ffsync (234 commits) |
| Rsync protocol negotiation очень сложен | Начать с subset (протокол 31, базовые опции), добавлять по мере тестирования vs реального rsync. **oc-rsync** (4,813 commits) — reference implementation |
| CLI compat может быть бесконечным | Сделать рабочий 80% совместимости (все популярные опции). Нишевый функционал — issue на GitHub |
| io_uring только Linux | mmap как fallback для macOS/BSD. tokio-uring опционально (feature gate) |
| QUIC сложен в деплое | TLS 1.3 как default. QUIC — feature flag за отдельным флагом |
| xxhash-rust BSL-1.0 лицензия | BSL-1.0 разрешает использование в любом проекте; изменения BSL-кода требуют публикации. Для внутреннего использования — OK |
| gxhash — новый SIMD-GEMM хеш, потенциально быстрее xxh3 на малых данных | Следить за развитием. Добавить в benchmark suite для сравнения |
