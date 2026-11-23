# Prsync — Ecosystem Deep Dive

**Date:** 2026-11-23
**Status:** Complete — crates.io, GitHub, community sources surveyed
**Scope:** All 12 dependency categories, alternatives, community references

---

## 1. Hashing

### Primary choices

| Crate | Version | Downloads | SIMD | License | Status |
|-------|---------|-----------|------|---------|--------|
| **`xxhash-rust`** | **0.8.21** | 147M total, 54M/90d | SSE2, AVX2, AVX512, NEON, WASM SIMD128 | BSL-1.0 | ✅ Активен, выпущен 4 дня назад |
| **`blake3`** | **1.8.7** | — | SSE2, SSE4.1, AVX2, AVX-512, NEON, WASM | Apache-2.0 / CC0-1.0 | ✅ Официальная имплементация, активна |
| **`twox-hash`** | **2.1.5** | 307M total, 82M/90d | — | MIT | ✅ Альтернатива xxhash, но без xxh3 |

### Детали xxhash-rust
- Версия синхронизирована с C-референсом: `0.8.*` = C `0.8.*`
- SIMD — только compile-time через `-C target-cpu=native`. Runtime dispatch **не реализован** — нужно своё резолвинг через `raw-cpuid` (как и запланировано в `simd_detect.rs`)
- One-shot API быстрее streaming — используем xxh3_128() однопроходный
- Лицензия BSL-1.0. Проверить совместимость с AGPL (ответ: BSL-1.0 разрешает использование в любом проекте, но изменения BSL-кода требуют публикации изменений — приемлемо для нас)

### Детали blake3
- Runtime CPU feature detection на x86 — встроен
- `rayon` feature даёт многопоточность (Merkle tree на внутренностях)
- Поддержка verified streaming, incremental updates, PRF/MAC/KDF/XOF
- Используется в ffsync как основной хеш

### Альтернативы (протестированы в [Rosetta Hashing Benchmark](https://blog.goose.love/posts/rosetta-hashing))

| Crate | Algorithm | Speed rank (KB–MB) | Примечание |
|-------|-----------|-------------------|------------|
| `xxhash-rust` (xxh3) | XXH3 | **#1** | Стабильно быстрейший на всех размерах |
| `blake3` | BLAKE3 | #2–3 | Крипто-уровень, ~5x медленнее xxh3 |
| `ahash` | aHash | #3–4 | Для HashMaps, не для чанков |
| `wyhash` | wyhash | #3–4 | Быстрый, но без SIMD в крейте |
| `gxhash` | GxHash | #2–3 | SIMD-GEMM-based, новый (2024) |
| `highwayhash` | HighwayHash | #5–6 | SIMD, но медленнее xxh3 |
| `rustc-hash` | FxHash | #6–7 | Только для коротких ключей |
| `meowhash` | MeowHash | #3–4 | AES-NI only, не портабельно |
| `cityhash` | CityHash | #5–6 | Google, legacy |

**Вердикт:** xxh3 остаётся быстрейшим non-cryptographic хешем. gxhash — интригующий новичок (GEMM-based SIMD), но экосистема мала. **Оставляем xxhash-rust + blake3.**

---

## 2. Compression

### Primary choices

| Crate | Version | Last release | License | Status |
|-------|---------|-------------|---------|--------|
| **`zstd`** | **0.14.3** | 1 day ago (Nov 2026) | BSD-3-Clause | ✅ Активен, 80 версий |
| **`lz4`** | **1.11.0** (C lib) | Nov 2026 | BSD-2-Clause / GPLv2 | ✅ **Multithreaded compression встроен в liblz4 v1.11.0!** |
| **`flate2`** | **1.1.9** | 2026 | MIT/Apache-2.0 | ✅ Для rsync-compat (zlib/deflate) |

### Детали zstd
- Биндинги к libzstd через `bindgen` (pre-generated), совместимость с C-API
- `zstd::stream::Encoder::multithread(level)` — многопоточное сжатие в коробке
- `zstd::bulk::compress()` — one-shot для чанков (быстрее streaming)
- MSRV: 1.64.0 — совместимо

### Детали lz4
- LZ4 v1.11.0 (ноябрь 2026) — **мажорное обновление**: 850+ коммитов, встроенная многопоточность liblz4
- Rust-крейт `lz4` (lz4-rs, v1.28.x) — биндинги к liblz4
- Для LAN/local: скорость сжатия ~1-2 ГБ/с/поток, распаковка ~5-8 ГБ/с
- **Важно:** lz4 v1.11.0 добавляет `LZ4F_compressFrame_MT` — можно сжимать фреймы в несколько потоков из коробки

### zlib-rs (pure Rust DEFLATE — новая альтернатива flate2)

| Crate | Version | Description |
|-------|---------|-------------|
| **`zlib-rs`** | **0.6.6** | Pure Rust DEFLATE, форк zlib-in-Rust от memoryruins |
| `miniz_oxide` | 0.9.1 | Pure Rust, зрелый |
| `libflate` | 2.3.0 | Pure Rust, без контроля уровней |
| `zenflate` | 0.4.0-dev | Новый pure-Rust DEFLATE (2026) |

**Бенчмарк DEFLATE-экосистемы (июль 2026, Ryzen 7950X):**
1. `libdeflater` (C bindings) — #1 по скорости (~2x быстрее zlib-rs)
2. `zlib-rs` — #2, ~80% от libdeflate
3. `flate2` (zlib-rs backend) — #3, ~такой же как zlib-rs
4. `miniz_oxide` — #4, ~30% от libdeflate
5. Прочие pure-Rust заметно медленнее

**Вердикт:** Для `--rsync-compat` используем `flate2` с backend-переключением (zlib-rs для pure Rust, C zlib для скорости). Для native mode — zstd (primary) + lz4 (LAN/local). **Меняем рекомендацию:** рассмотреть `zlib-rs` как default backend для flate2 (pure Rust, безопасно).

---

## 3. Content-Defined Chunking

### Основные опции

| Crate | Version | Stars | Подход | Статус |
|-------|---------|-------|--------|--------|
| **`fastcdc`** | **5.0.0** | 80+ | FastCDC классический | ✅ Активен, pure Rust, nlfiedler |
| **`mothcdc`** | **0.7.2** | новый | FastCDC + caterpillar (Chonkers 2025) + VectorCDC (FAST '25) | 🔥 **Новый лидер** |
| `mincdc` | — | — | Базовый MinCDC от Orson Peters | ⬅️ родитель mothcdc |
| `chunkrs` | 0.1.x | новый | Streaming-first, strict determinism | ⚠️ Слишком новый |
| `clast` | 0.1.x | новый | Modular CDC library | ⚠️ Сырой |

### FastCDC v5.0.0
- Pure Rust, несколько вариантов алгоритма
- Gear-hash rolling window
- `fastcdc::FastCDC` — основной API
- Лицензия: MIT / Apache-2.0
- 3.1.0 → 5.0.0 — мажорный скачок, много изменений

### MothCDC — **рекомендован к рассмотрению**
Форк MinCDC с двумя ключевыми улучшениями:
1. **Caterpillar layer** (из Chonkers, Berger 2025) — склеивает повторяющиеся идентичные чанки в один + счётчик повторений. На почти пустом 200 MB дисковом образе: 182,701 записей → 7,798 (−96%).
2. **Ускорение из VectorCDC** (FAST '25, Udayashankar et al.) — SIMD-оптимизации границ.

Бенчмарки (UWASL dedup-bench, AMD EPYC AVX2, цель 8KB чанки):
- MothCDC быстрее MinCDC на повторяющихся данных
- Сравнение с VectorCDC, FastCDC, AE, rama, Pág (ZPA) — MothCDC показывает лучшее сжатие метаданных при сопоставимой скорости

**Вердикт:** Реализуем FastCDC самостоятельно (контроль над алгоритмом, SIMD-оптимизации). MothCDC — интересный референс для улучшений (caterpillar). Брать fastcdc крейт как стартовую точку или писать свой — решать при Phase 0.

---

## 4. CLI Parsing

| Crate | Version | Binary size | API style | Status |
|-------|---------|------------|-----------|--------|
| **`clap`** | **4.6.6** | 791 KB (stripped) | Derive + Builder | ✅ Стандарт де-факто |
| `bpaf` | 0.9.27 | 594 KB (−25%) | Derive | ✅ Зрелый, быстрее компиляция |
| `argh` | 0.1.19 | ~430 KB (−45%) | Derive | ⚠️ Меньше фич, нет subcommands |
| `lexopt` | 0.3.x | ~180 KB (−77%) | Hand-written | ✅ Минимализм, нет codegen |
| `pico-args` | 0.5.x | ~200 KB | Hand-written | ✅ Аналог lexopt |

**Сравнение с imbolc/cli-parser-size (Rust 1.97.1, aarch64):**
- clap: 791 KB файл, 733 KB .text (100% база)
- bpaf: 594 KB файл, 518 KB .text (75%)
- argh: ~430 KB, ~340 KB .text (54%)
- lexopt: ~180 KB, ~130 KB .text (17%)
- pico-args: ~200 KB, ~150 KB .text (19%)

**Вердикт:** Для native mode — `clap` (стабильность, экосистема, все фичи). Для `--rsync-compat` — **пишем кастомный парсер** (rsync имеет уникальные правила парсинга, которые clap не покроет). Возможна комбинация: clap для базовых опций + собственный парсер для compat-режима.

---

## 5. Parallelism & Concurrency

| Crate | Version | Purpose | Status |
|-------|---------|---------|--------|
| **`rayon`** | **1.10.0** | Work-stealing parallel iterators | ✅ Стандарт |
| **`crossbeam`** | **0.8.4** | Channels, deques, sharded locks | ✅ Стандарт |
| `crossbeam-channel` | 0.5.13 | Bounded/unbounded channels | ✅ Наш выбор для pipeline |
| `st3` | 0.2.x | Lock-free bounded work-stealing queues | 🔍 Альтернатива crossbeam-deque |
| `tokio` | 1.54.1 | Async runtime (201 версия!) | ✅ Для control plane |

### Детали crossbeam
- `crossbeam-channel` — bounded channels с блокирующими и non-blocking операциями
- `crossbeam-deque` — Chase-Lev work-stealing deque (unbounded)
- `crossbeam-epoch` — Epoch-based GC для lock-free структур

### st3 — новая альтернатива
- Lock-free, bounded, FIFO/LIFO work-stealing queues
- Использует фиксированную ёмкость (как Tokio scheduler) — без аллокаций
- FIFO: основан на Tokio queue, улучшенный API
- LIFO: новое lock-free решение, быстрее Chase-Lev deque
- **Интересно:** для bounded pipeline (где overflow идёт в глобальный injector) st3 может быть производительнее crossbeam-deque

### Tokio 1.54.1
- 201 версия, стабильный API
- `tokio::sync::mpsc` — каналы для bounded/unbounded
- `tokio::sync::oneshot` — одноразовые каналы
- Work-stealing scheduler (для задач, не для данных)

**Вердикт:** crossbeam-channel для data pipeline (чанки → хеши → матчинг → запись). rayon для embarrassingly parallel (параллельный хешинг чанков). **Рассмотреть st3** для высокопроизводительной bounded очереди в горячем пути. Tokio — только для control plane (listen, accept, сигналы), не для data plane.

---

## 6. I/O & File Operations

| Crate | Version | Purpose | Status |
|-------|---------|---------|--------|
| **`memmap2`** | **0.9.12** | Memory-mapped files | ✅ Активен, 37 версий, MSRV 1.65 |
| **`tokio-uring`** | **0.5.0** | io_uring async runtime | ✅ tokio-rs проект, 147 коммитов |
| `io-uring` | 0.6.x | Low-level io_uring bindings | ✅ Под капотом tokio-uring |

### Детали memmap2
- Cross-platform: Linux, macOS, Windows, *BSD
- `MmapOptions::map()` — стандартное отображение
- `MmapMut::make_exec()` — для исполнимых регионов
- `Mmap::lock()` — mlock для страниц (опция)
- MSRV 1.65.0 — совместимо с нашим тулчейном

### Детали tokio-uring
- Версия 0.5.0 — стабильная, compatible с Tokio
- API: `tokio_uring::fs::File` — read_at/write_at с владением буферами
- Внутри: io-uring crate + tokio runtime bridge
- **В production** используется в ограниченном числе проектов (Reddit: "Anyone actually using io_uring with Rust in production?" — да, но осторожно)
- **Фоллбэк:** на не-Linux системах или kernel < 5.10 — `pread/pwrite` через std

### Альтернативы (новые)
- **`glommio`** — DataCenter runtime на io_uring (от chronik). Мощный, но целый runtime со своим scheduler. Несовместим с Tokio. **Не рекомендуется** — оверхед для нашей задачи.
- **`monoio`** — Лёгкий async runtime на io_uring. Альтернатива tokio-uring, но меньше экосистема.
- **`compio`** — Свежий io_uring-driven runtime. Ещё слишком новый.

### Новое в Rust FS API (nightly, #![feature(fs_try_exists)])
- `std::path::Path::try_exists()` — стабилизируется, альтернатива `.exists()` с обработкой ошибок

**Вердикт:** `memmap2` для read-only доступа, `tokio-uring` для async I/O (feature gate, опционально). Для Phase 0 — `memmap2` + `PositionalWriter` через std::fs.

---

## 7. Network & Transport

| Crate | Version | Purpose | License | Status |
|-------|---------|---------|---------|--------|
| **`rustls`** | **0.23.46** | TLS 1.2/1.3 | Apache-2.0 / MIT / ISC | ✅ Production-ready, 119 версий |
| **`quinn`** | **0.11.x** | QUIC (HTTP/3) | Apache-2.0 / MIT | ✅ Стабильный |
| `ssh2` | 0.9.x | SSH (libssh2 bindings) | MIT / Apache-2.0 | ✅ Зрелый |

### Детали rustls
- Полный TLS 1.2 и 1.3 (клиент + сервер)
- **Безопасность по умолчанию:** безопасные шифры, никакого unsafe API, obsolete crypto отключена
- Финансируется Prossimo (Joe Birr-Pixton full-time)
- `rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])` — форсируем TLS 1.3
- TOFU (Trust On First Use) — fingerprint сертификата при первом подключении, проверка при последующих

### Детали quinn
- QUIC транспорт поверх UDP
- 0-millisecond handshake при возобновлении
- Мультиплексирование потоков без head-of-line blocking
- Feature gate: `--features quic` — опционально

### SSH2 — для rsync-compat
- Биндинги к libssh2 (C library)
- `ssh2::Session::new() → tcp.connect() → session.handshake() → session.channel()` — запуск rsync --server на удалённой стороне
- Feature gate: `--features ssh` (зависит от C-крейта, сложнее сборка)

### oc-rsync reference (oferchen/rsync)
- **4,813 коммитов**, v0.6.4, pure Rust
- Реализует rsync protocol 28–33 (SSH, daemon, local modes)
- Passes upstream rsync 3.5.2 testsuite
- **Огромный референс** для `--rsync-compat` режима
- Binary name: `oc-rsync` (ставится рядом с системным rsync)

**Вердикт:** `rustls` дефолтный TLS. `quinn` → feature gate. `ssh2` → compat feature. **oc-rsync — MUST-READ референс** перед Phase 3 (rsync protocol compat).

---

## 8. ffsync — Primary Reference Implementation

**Статус: v2.0.0 stable**, 234 commits, MIT/Apache-2.0
**Автор:** bennischober
**GitHub:** github.com/bennischober/ffsync

### Что реализовано
- ✅ Single-file и directory-tree sync между peers
- ✅ TLS шифрование
- ✅ Resume прерванных передач
- ✅ Exclude patterns
- ✅ Parallel conversations (многопоточная передача)
- ✅ QUIC transport
- ✅ Warm starts (persistent chunk index)
- ✅ Rename detection
- ✅ **Всё это без демона, без конфига**

### Архитектура ffsync vs наша

| Компонент | ffsync | prsync (план) |
|-----------|--------|---------------|
| Chunking | FastCDC | FastCDC (+ caterpillar) |
| Hashing | BLAKE3 | xxh128 default, BLAKE3 optional |
| Compression | zstd | zstd default, lz4 LAN |
| Transport | TLS (+ QUIC) | TLS + TCP + SSH + QUIC |
| Wire protocol | Hand-rolled, dependency-light | 17 frame types (proto/) |
| Parallelism | Многопоточный | Pipeline: scanner → hasher → matcher → writer |
| CLI | ffsync-specific | Rsync-compat + native |
| License | MIT / Apache-2.0 | MIT / Apache-2.0 |

**Вердикт:** ffsync — подтверждение, что архитектура prsync валидна. **Можно заимствовать идеи** из wire protocol и pipeline-дизайна. ffsync не поддерживает rsync-синтаксис — это наше ключевое отличие.

---

## 9. Testing & Benchmarking Ecosystem

### Test runners

| Инструмент | Версия | Описание |
|-----------|--------|----------|
| **`cargo-nextest`** | **0.9.152** | Самый активный test runner. Junit XML, sandboxing, per-test timeout. |
| `cargo test` | Built-in | Стандартный, медленнее Nextest |

### Snapshot testing

| Инструмент | Описание |
|-----------|----------|
| **`insta`** | Snapshot testing: inline/external/screenshots. VS Code extension. `cargo insta review` |

### Property-based testing

| Инструмент | Описание |
|-----------|----------|
| **`proptest`** | Стратегии генерации данных. `proptest-derive` для #[proptest] атрибута. |

### Concurrency testing

| Инструмент | Описание |
|-----------|----------|
| **`loom`** | Модель-проверка переключений потоков. Замена std::sync на loom-аналоги. |

### Mocking

| Инструмент | Описание |
|-----------|----------|
| **`mockall`** | `#[automock]` для трейтов. Для тестирования сети/FS. |

### Benchmarking

| Инструмент | Версия | Способ | Достоинства | Недостатки |
|-----------|--------|--------|-------------|------------|
| **`criterion`** | 0.5.x | Wall-clock | Стабильный стандарт, статистика, сравнение регрессий | Чувствителен к нагрузке системы |
| **`divan`** | 0.1.x | Wall-clock | Красивый вывод, быстрая настройка, nightly | Меньше экосистема |
| **`iai`** | 0.1.x | Instruction count | Стабилен (не зависит от CPU freq), только x86_64 | Не меряет кэш/память |
| **`dhat`** | 0.3.x | Heap profiling | Поиск лишних аллокаций | Только --cfg dhat |

### CI инструменты

| Инструмент | Назначение |
|-----------|-----------|
| `cargo-deny` | Лицензии + advisory check |
| `cargo-audit` | Быстрая проверка advisory DB |
| `cargo-semver-checks` | Проверка breaking changes API |
| `typos` | Поиск опечаток |
| `cargo-machete` | Поиск неиспользуемых зависимостей |
| `cargo-llvm-cov` | Source-based code coverage |
| `taiki-e/install-action` | Быстрая установка CI тулов |

---

## 10. SIMD Ecosystem

| Crate | Назначение | Статус |
|-------|-----------|--------|
| **`std::simd`** (nightly) | Портабельный SIMD (#86656, portable_simd) | ✅ В std. nightly-only. Наш выбор. |
| **`raw-cpuid`** | CPU feature detection | ✅ Стабильный, зрелый |
| `core_simd` | Внутренности std::simd | — |

### std::simd (Portable SIMD)
- Стабилизируется (nightly, tracking issue #86656)
- API: `Simd<T, N>`, `u32x4`, `f32x8`, `i64x4`
- Непривязан к конкретному железу — компилятор маппит на целевую архитектуру
- Для нас: простая оптимизация rolling checksum, gear-hash таблицы

### raw-cpuid
- Детекция на старте: AVX2, SSE4.2, AVX-512, NEON
- `CpuFeatures::detect()` → enum dispatch

**Вердикт:** std::simd portable API для SIMD-операций (gear hash, rolling checksum). raw-cpuid для runtime-детекции. xxhash-rust уже использует свои SIMD-пути через compile-time фичи — не конфликтует.

---

## 11. Инструменты профилирования (Nix окружение)

| Инструмент | Назначение | Уже в flake.nix? |
|-----------|-----------|-----------------|
| `perf` (linuxPackages.perf) | CPU profiling, syscall tracing | ✅ |
| `flamegraph` | Flamegraph визуализация | ✅ |
| `cargo-flamegraph` | Автоматический flamegraph | ✅ |
| `valgrind` | Callgrind, cachegrind | ✅ |
| `heaptrack` | Heap profiling | ✅ |
| `hyperfine` | CLI бенчмаркинг | ✅ |
| `iperf3` | Network throughput тесты | ✅ |
| `ethtool` | NIC конфигурация | ✅ |
| `bandwhich` | Per-process bandwidth | ✅ |
| `cargo-llvm-cov` | Code coverage | ✅ |
| `cargo-fuzz` | Fuzz testing | ✅ |

---

## 12. Reference Projects на GitHub

| Проект | Звёзды | Коммиты | Описание | Релевантность |
|--------|--------|---------|----------|---------------|
| **ffsync** | — | 234 | Parallel FastCDC + BLAKE3 + zstd, TLS | ⭐ **Прямой аналог** — наша архитектура |
| **oc-rsync** (oferchen/rsync) | — | **4,813** | Pure Rust rsync reimplementation, protocol 28-33 | ⭐ **Для compat режима** |
| **rclone** | 50k+ | — | Cloud-sync king (Go) | Можно изучать архитектуру parallel transfers |
| **zlib-rs** | — | — | Pure Rust DEFLATE | Для compat-режима |
| **zenflate** | — | — | Новый pure Rust DEFLATE | Бенчмарк-референс |

---

## Итоговые рекомендации по обновлению Cargo.toml

### Базовые (Phase 0)
```toml
[dependencies]
xxhash-rust = { version = "0.8", features = ["xxh3"] }
blake3 = { version = "1.8", features = ["rayon"] }
memmap2 = "0.9"
clap = { version = "4.6", features = ["derive"] }
fastcdc = "5.0"                          # или свой FastCDC
```

### Phase 1 (параллелизация)
```toml
rayon = "1.10"
crossbeam-channel = "0.5"
crossbeam-deque = "0.8"                  # опционально, или st3
st3 = "0.2"                              # альтернатива crossbeam-deque
```

### Phase 2 (сеть)
```toml
rustls = { version = "0.23", features = ["ring"] }
tokio = { version = "1.54", features = ["full"] }
tokio-uring = { version = "0.5", optional = true }
quinn = { version = "0.11", optional = true }
```

### Phase 3 (compat)
```toml
ssh2 = { version = "0.9", optional = true }
flate2 = { version = "1.1", default-features = false, features = ["zlib-rs"] }  # zlib-rs backend
zstd = { version = "0.14", features = ["experimental"] }
lz4 = { version = "1.28", optional = true }
```

### Dev
```toml
[dev-dependencies]
criterion = { version = "0.5", features = ["html_reports"] }
proptest = "1.5"
insta = { version = "1.41", features = ["yaml", "json"] }
mockall = "0.13"
```

### Обновлённый flake.nix
```nix
# Добавить в devTools:
# cargo-nextest — через taiki-e/install-action, не через nixpkgs
# pkgs.zlib-rs — если нужен pure Rust DEFLATE
```
