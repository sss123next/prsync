# Prsync: High-Performance rsync Clone — Architecture & Implementation Plan

**Дата:** 2026-11-23
**Автор:** Research Agent
**Версия:** v0.2-draft *(updated: ecosystem deep-dive)*

---

## 1. Язык: Rust

### Почему Rust

| Критерий | Rust | C/C++ | Zig | Go |
|----------|------|-------|-----|-----|
| Memory safety без GC | ✅ | ❌ | ⚠️ opt-in | ✅ (но GC-style) |
| Zero-cost abstractions | ✅ | ✅ | ✅ | ❌ (runtime) |
| Portable SIMD (`std::simd`) | ✅ stable | ⚠️ compiler-specific | ⚠️ unstable | ❌ |
| SIMD blake3/xxhash crates | ✅ mature | ✅ reference | ⚠️ few | ❌ |
| io_uring / async I/O | ✅ tokio-uring | ✅ (raw) | ✅ | ❌ |
| Work-stealing parallelism | ✅ rayon/crossbeam | ⚠️ pthreads | ⚠️ std lib | ✅ goroutines (но heavy) |
| C ABI interop | ✅ | native | ✅ | ❌ |
| Существующие референсы | **ffsync**, oc-rsync | rsync сам | — | — |
| Экосистема CLI (clap) | ✅ зрелая | — | — | ❌ |

**Вердикт:** Rust — единственный язык, сочетающий безопасность памяти, SIMD-абстракции в стабильной версии, зрелую экосистему параллелизма и существующие референсные реализации (ffsync, oc-rsync). Zig был бы вторым кандидатом, но беднее экосистема и отсутствие стабильной SIMD.

---

## 2. Ключевые библиотеки (Cargo crates)

### 2.1 CLI и совместимость

| Библиотека | Назначение | Примечание |
|-----------|-----------|-----------|
| `clap` v4+ | Парсинг аргументов | Стандарт де-факто, derive API |
| Собственный `rsync_args` модуль | Кастомный парсер для rsync-совместимости | Для `--rsync-compat` читает аргументы как rsync (позиционные, короткие, длинные, без `=` в некоторых опциях). Реализация по образцу `oc-rsync/cli` |

**Стратегия совместимости:**
- **Без `--rsync-compat`:** используем `clap` derive + собственные имена опций. По возможности те же буквы что у rsync (`-a`, `-v`, `-z`).
- **С `--rsync-compat`:** включаем кастомный парсер, который интерпретирует аргументы по правилам rsync(1) (включая все 100+ опций, trailing slash семантику, `--filter` правила и т.д.).

### 2.2 SIMD-ускоренное хеширование

| Крейт | Алгоритм | SIMD | Скорость (1 ядро i7-9700K) |
|-------|----------|------|---------------------------|
| `xxhash-rust` (xxh3 feat) | xxh3/xxh128 | SSE2, AVX2, AVX512, NEON | ~59 ГБ/с |
| `blake3` | BLAKE3 | SSE2, SSE4.1, AVX2, AVX-512, NEON, WASM | ~12 ГБ/с |
| `gxhash` (альтернатива) | GxHash | SIMD-GEMM-based | ~25-40 ГБ/с (малые данные) |
| `md-5` (совместимость) | MD5 | — | ~0.6 ГБ/с |
| `sha1`, `sha2` (совместимость) | SHA1/256/512 | частично | ~0.8 ГБ/с |

**Выбор по умолчанию:** xxh128 (максимальная скорость). При `--rsync-compat` с оригинальным rsync — согласование чексуммы через протокол (xxh128, xxh3, xxh64, md5, sha1).

**Детектирование SIMD на старте:** проверка `raw_cpuid::cpuid_count()` для AVX2/SSE4.2, выбор оптимального ядра. Минимальное требование — SSE4.2.

### 2.3 Сжатие

| Крейт | Алгоритм | Многопоточность | Скорость сжатия | Скорость распаковки |
|-------|----------|----------------|-----------------|-------------------|
| `zstd` | Zstandard | ✅ `zstd::stream::Encoder::multithread()` | ~500 МБ/с/поток (lvl 1) | ~2-3 ГБ/с |
| `lz4` | LZ4 | ✅ **MT в liblz4 v1.11.0** (`LZ4F_compressFrame_MT`) | ~1-2 ГБ/с | ~5-8 ГБ/с |
| `flate2` + `zlib-rs` backend (совместимость) | zlib/deflate | ❌ per-chunk | ~250 МБ/с (zlib-rs) | ~400 МБ/с |
| `miniz_oxide` (совместимость, fallback) | zlib/deflate | ❌ | ~80 МБ/с | ~150 МБ/с |

**По умолчанию:** zstd -1 (или lz4 на локальных ФС / сети ≥10G). При `--rsync-compat` — согласование через протокол (zstd, lz4, deflate). **flate2 использует zlib-rs backend** (pure Rust, ~80% скорости C libdeflate).

### 2.4 Content-Defined Chunking (CDC)

**Алгоритм:** FastCDC (Gear hash + chunk size boundaries).
**Имплементация:** или `fastcdc` крейт, или собственная на основе ffsync reference.

**Параметры:**
- Целевой размер чанка: 64 KiB для файлов > 16 MiB; 16 KiB для меньших
- Адаптивный: 64/256/1024 KiB в зависимости от файла
- Минимальный: половина target, максимальный: удвоенный target

**Параллельный CDC:** ffsync доказал — один чанкер на ядро, распределение регионов файла через crossbeam channel.

### 2.5 Асинхронный I/O

| Крейт | Назначение |
|-------|-----------|
| `tokio` | Async runtime для control plane (сеть, TLS, прогресс) |
| `tokio-uring` | io_uring-based async file I/O (Linux 5.10+) |
| `mmap` | Memory-mapped файлы для zero-copy hashing |

**Стратегия:** Data plane (scan → hash → compare) на dedicated OS threads с crossbeam каналами (не async — CPU-bound). Control plane (listeners, TLS, progress, REST API) на tokio.

### 2.6 Сеть

| Крейт | Назначение |
|-------|-----------|
| `rustls` | TLS 1.3 с TOFU fingerprint pinning |
| `quinn` | QUIC transport (мультиплексирование потоков) |
| `ssh2` | SSH transport (для --rsync-compat) |
| `tokio::net` | TCP listeners |

**Собственный wire protocol:** по образцу ffsync (17 frame types, length-prefixed, no protobuf). В `--rsync-compat` — native rsync protocol 30+ через SSH.

### 2.7 Параллелизм

| Крейт | Назначение |
|-------|-----------|
| `crossbeam-channel` | Bounded channels для pipeline (scanner → hasher → matcher → transfer) |
| `rayon` | Parallel tree walk, parallel directory traversal, parallel hashing |
| `st3` (альтернатива crossbeam-deque) | Lock-free bounded work-stealing queue (FIFO/LIFO). Без аллокаций в горячем пути, быстрее Chase-Lev deque для bounded pipeline |
| `std::thread` | Dedicated OS threads для data plane |

---

## 3. Архитектура

### 3.1 Pipeline

```
┌──────────┐    ┌──────────┐    ┌──────────┐    ┌────────────┐    ┌──────────┐
│  Tree    │───▶│  File    │───▶│  Chunk   │───▶│  Transfer  │───▶│ Receiver  │
│  Walk    │    │  Scanner │    │  Matcher │    │  Engine    │    │  Writer   │
│ (rayon)  │    │ (CDC+N)  │    │ (delta)  │    │ (N-stream) │    │ (pre-alloc)│
└──────────┘    └──────────┘    └──────────┘    └────────────┘    └──────────┘
                    │                               ▲
                    ▼                               │
              ┌──────────┐                   ┌──────────┐
              │  Hasher   │                   │  Network  │
              │ (BLAKE3/  │                   │ (TLS/QUIC/│
              │  xxh128)  │                   │  SSH)     │
              │  N cores  │                   │  +zstd    │
              └──────────┘                   └──────────┘
```

### 3.2 Thread Model

| Группа | Кол-во потоков | Привязка к CPU | Назначение |
|--------|---------------|---------|-----------|
| Scanner pool | N (core count) | да | Параллельный CDC каждого файла |
| Hasher pool | N (core count) | да | SIMD-хеширование чанков |
| Matcher | 1 | нет | Сравнение мапы чанков source vs dest |
| Transfer (sender) | configurable | нет | Отправка недостающих чанков |
| Transfer (receiver) | configurable | нет | Приём и позиционная запись |
| Tree walk | 1 per FS root | нет | Обход дерева через rayon |
| Async runtime | tokio worker threads | нет | TLS, прогресс, управление |

### 3.3 Режимы работы

#### Режим A: Native (максимальная скорость)
- **Протокол:** кастомный length-prefixed binary поверх TLS 1.3 или QUIC
- **Транспорт:** прямое TCP-соединение (порт конфигурируемый, дефолт 8731)
- **Дельта:** FastCDC + xxh128, параллельный сканер
- **Сжатие:** zstd -1 или lz4
- **Параллельные стримы:** да (K параллельных «разговоров», как ffsync)
- **Память:** mmap + bounded channels, O(chunks)
- **Индексы:** персистентные (warm start)

#### Режим B: Rsync-Compat (--rsync-compat)
- **Протокол:** rsync protocol 30-33
- **Транспорт:** SSH (с возможностью rsync daemon)
- **Дельта:** rolling checksum + согласованная чексумма (xxh128 предпочтительно)
- **Сжатие:** согласованное (zstd, lz4, zlib, none)
- **Параллельные стримы:** 1 (ограничение протокола rsync)
- **Память:** как rsync (хеш-таблица на все блоки)
- **Изменения против оригинального rsync:** быстрые алгоритмы по умолчанию, многопоточный CDC вместо однопоточного rolling checksum, xxh128 вместо md5

#### Режим C: Rsync-Compat+ (--rsync-compat --fast)
- **Протокол:** rsync protocol 30-33
- **Транспорт:** SSH
- **Дельта:** FastCDC (не rolling checksum) — разрыв совместимости дельты, но файлы всё равно корректно передаются (целиком, если дельта не совпадает)
- **Параллельные стримы:** несколько SSH-соединений (шардинг дерева)

### 3.4 Default Config (Speed-First)

```toml
[defaults]
checksum = "xxh128"           # fastest SIMD hash
compression = "zstd-1"        # fast zstd level
threads = "auto"              # core count for scan/hash
transfer-streams = 4          # parallel network streams
block-size = "64k-256k-1m"    # adaptive (min-target-max)
warm-start = true             # persist chunk indexes
transport = "tls"             # native TLS 1.3
port = 8731                   # native protocol port
progress = true               # show progress by default
nice = -5                     # bump priority

[hardware]
min-cpu = "sse4.2+avx"        # absolute minimum
recommended = "avx2"          # target optimization level
```

### 3.5 CLI Argument Compatibility Map

```
rsync -avz source/ host:dst/          →  prsync -avz source/ host:dst/
rsync -aH --delete --stats source dst →  prsync -aH --delete --stats source dst
rsync --rsync-compat ...              →  precisely rsync behavior
```

**Non-goals:** мы не обязаны поддерживать `rsyncd.conf` daemon mode (но можем через compat). rsync-ssl, rrsync — не нужны.

---

## 4. Сравнение с существующими проектами

| Проект | Язык | Parallel CDC | rsync CLI | Protocol | Focus |
|--------|------|-------------|-----------|----------|-------|
| **rsync 3.5.2** | C | ❌ | native | rsync 33 | Universal |
| **ffsync v2.0** | Rust (234 commits) | ✅ FastCDC + BLAKE3 + zstd | ❌ | custom (TLS/QUIC) | Fast link big files |
| **oc-rsync v0.6.4** | Rust (**4,813** commits) | ❌ rolling checksum | ✅ **full** (100% rsync syntax) | rsync 28-33, SSH/daemon | Rust reimpl, passes rsync testsuite |
| **openrsync** (OpenBSD) | C | ❌ | ⚠️ | rsync ≤30 | Security (pledge+unveil) |
| **Prsync (this)** | **Rust** | **✅ FastCDC (+caterpillar opt.)** | **✅ full (compat)** | **dual** (native + rsync 28-33) | **10G+ speed** |

---

## 5. Этапы разработки

### Фаза 0: Прототип ядра (2-3 недели)
- [ ] Базовый FastCDC chunker (single-thread)
- [ ] BLAKE3/xxh128 хеширование
- [ ] Memory-mapped file I/O
- [ ] zstd компрессия/декомпрессия
- [ ] Сравнение чанков source vs dest
- [ ] Позиционная запись в destination
- [ ] Single-thread transfer через TCP
- [ ] CLI с минимальным набором опций (-v, source, dest)

**Измеримый результат:** `prsync bigfile local_copy` — работает. Бенчмарк vs rsync.

### Фаза 1: Параллелизация (3-4 недели)
- [ ] Параллельный CDC: N chunkers через crossbeam
- [ ] Параллельное хеширование: rayon
- [ ] Pipeline: scanner → channel → hasher → channel → matcher
- [ ] Параллельные network streams (K TCP-соединений)
- [ ] io_uring для file I/O (tokio-uring)
- [ ] Авто-детекшн SIMD (cpuid)
- [ ] Выбор оптимального хеша/компрессии под железо

**Цель:** Утилизация 10GbE на больших файлах (>80% линии).

### Фаза 2: Сеть и протокол (3-4 недели)
- [ ] Кастомный wire protocol (length-prefixed frames)
- [ ] TLS 1.3 (rustls) с TOFU
- [ ] QUIC transport (quinn) — опционально
- [ ] Многофайловая синхронизация (tree walk)
- [ ] Manifest exchange (список файлов и их чанков)
- [ ] Resumability (сохранение состояния при обрыве)
- [ ] Warm start (персистентный chunk index)

**Цель:** prsync source/ host:dst/ — работает как rsync, но быстрее.

### Фаза 3: Rsync-совместимость (4-6 недель)
- [ ] `--rsync-compat` парсер аргументов (100% rsync синтаксис)
- [ ] SSH transport (через `ssh2` крейт или exec ssh)
- [ ] Rsync protocol 30-33 negotiation
- [ ] Rolling checksum implementation (SIMD-accelerated)
- [ ] Совместимые чексуммы (md5, sha1, xxh128)
- [ ] Совместимая компрессия (zlib, zstd)
- [ ] Exit codes, stats output, signal handling
- [ ] `--delete`, `--link-dest`, `--copy-dest`, `--partial`, `--inplace`
- [ ] ACLs/xattrs совместимость (minimal — extended attributes)

**Цель:** `prsync --rsync-compat -avz source/ host:dst/` работает как `rsync -avz source/ host:dst/`.

### Фаза 4: Полировка и масштабирование (2-3 недели)
- [ ] --progress с ETA (человеко-читаемый)
- [ ] --stats
- [ ] --dry-run
- [ ] --exclude/include patterns
- [ ] --files-from
- [ ] Daemon mode (TCP listener, конфиг)
- [ ] Бенчмарки против rsync 3.5.2, rclone, ffsync
- [ ] Fuzz testing протокола
- [ ] CI/CD

**Цель:** Стабильный релиз v1.0.0.

---

## 6. Ключевые риски

| Риск | Вероятность | Смягчение |
|------|------------|-----------|
| CDC качество дедупликации хуже, чем rolling checksum у rsync на мелких изменениях | Средняя | Бенчмарки на реальных данных. FastCDC с малым чанком (16/32 KiB) для документов |
| io_uring сложнее, чем mmap | Низкая | Начать с mmap (ffsync доказал — работает), io_uring как опция |
| Совместимость rsync-протокола требует огромных тестов | Высокая | Начать с subset опций, expand по мере тестирования против реального rsync 3.5.2 |
| QUIC реализация может быть нестабильна | Средняя | Сделать опциональной (feature flag), TLS 1.3 как default |

---

## 7. Первые шаги (что сделать прямо сейчас)

1. Инициализировать Cargo проект в `src/`
2. Реализовать FastCDC chunker как standalone крейт
3. Подключить `xxhash-rust` + `blake3` + `zstd`
4. Написать бенчмарк: mmap → fastcdc → xxh128 → zstd → write
5. Сравнить с `rsync --whole-file bigfile copy`

**Технологический стек:** Rust minimum 1.80 (stable SIMD), Linux 5.10+ (io_uring), macOS 15+ (O_RESOLVE_BENEATH). CI на GitHub Actions.
