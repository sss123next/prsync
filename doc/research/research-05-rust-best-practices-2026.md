# Research: Лучшие практики Rust 2026

**Дата:** 2026-11-23
**Проект:** prsync (nightly 2026-11-01, edition 2021 → 2024)
**Цель:** Компактный свод практик для высокопроизводительного Rust-разработки (10G+ LAN, SIMD, многопоточность)

---

## 1. TDD в Rust 2026

### Фреймворки

| Инструмент | Назначение | Статус в prsync |
|-----------|-----------|----------------|
| **`cargo-nextest`** | Современный test runner: параллельный запуск, JUnit XML, sandboxing, per-test timeout | 👍 **Рекомендован** вместо `cargo test` |
| **`insta`** | Snapshot-тестирование: `assert_snapshot!(result)` — автообновление с `cargo insta review` | 👍 для регрессионных тестов вывода |
| **`proptest`** | Property-based: генерация тысяч входов вместо хардкода | 🔄 для дельты/чанкинга |
| **`loom`** | Concurrency testing: симуляция переключений потоков, поиск deadlock/data race | 🔄 для параллельного chunker/transfer |
| **`mockall`** | Автомокинг трейтов (macro `#[automock]`) | 🔄 для тестов сети/FS |

### Организация тестов

```rust
// — Unit-тесты: прямо в модуле под #[cfg(test)]
// src/transfer/sender.rs
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_manifest() { ... }

    #[proptest]
    fn test_roundtrip_chunk(#[strategy(any::<Vec<u8>>())] data: Vec<u8>) {
        let hash = blake3::hash(&data);
        assert_eq!(blake3::hash(&data), hash);
    }
}
```

- **Integration** — `tests/` для сквозных тестов (send+receive loopback)
- **Doc-tests** — только для публичного API (`src/lib.rs`); `cargo test --doc`
- **Helper macros** — вынос setup-логики в `#[cfg(test)] mod` или `test-helpers` crate

### Покрытие

```bash
# Только через bash — раздел noexec
cargo llvm-cov --lcov --output-path lcov.info      # генерация
cargo llvm-cov report --html --output-dir cov_html  # HTML-отчёт
```

- CI: `taiki-e/install-action` для `cargo-llvm-cov`
- Порог: `--fail-under-lines 80` (ядро), 60 (общее)

---

## 2. Современный Rust-код (edition 2021 → 2024)

### Идиомы

```rust
// let-else — ранний выход (стабилизирован в 1.65)
let Ok(header) = frame.parse_header() else {
    return Err(FrameError::InvalidHeader);
};

// if-let chains (MSRV 1.75+)
if let Some(meta) = manifest.meta(checksum)
    && meta.size >= MIN_CHUNK_SIZE
{
    process_chunk(meta);
}

// let-chains (стабилизированы к 2024)
if let Some(value) = map.get(key)
    && let Ok(parsed) = value.parse::<u64>()
{
    // ...
}

// TAIT (type_alias_impl_trait) — nightly
// позволяет хранить impl Trait в типажах
pub type ChunkHasher = impl Hash;
pub fn make_hasher() -> ChunkHasher {
    blake3::Hasher::new()
}

// AFIT (async_fn_in_trait) — nightly, стабилизируется в 2024 edition
pub trait Transport {
    async fn send_frame(&mut self, frame: Frame) -> Result<()>;
    async fn recv_frame(&mut self) -> Result<Frame>;
}
```

### SIMD (портабельный)

```rust
// std::simd — nightly, портабельный SIMD (rustc 1.75+)
#![feature(portable_simd)]
use std::simd::*;

#[inline]
pub fn checksum_chunk(data: &[u8]) -> u32 {
    let mut acc = u32x4::splat(0);
    for chunk in data.chunks_exact(16) {
        let vec = u32x4::from_ne_bytes(
            <[u8; 16]>::try_from(chunk).unwrap()
        );
        acc += vec;
    }
    acc.reduce_sum()
}
```

Для prsync: `simd_detect.rs` → `std::simd` с fallback на скаляр.

### Линтеры и форматтер

```bash
# .cargo/config.toml
[target.x86_64-unknown-linux-gnu]
rustflags = [
    "-C", "target-cpu=native",
    "-W", "clippy::pedantic",
    "-W", "clippy::nursery",
    "-W", "clippy::unwrap_used",
    "-W", "clippy::missing_errors_doc",
    "-A", "clippy::module_name_repetitions",  # для prsync норм
]
```

```rust
// rustfmt.toml (предпочитаем nightly-форматтер)
max_width = 100
hard_tabs = false
tab_spaces = 4
newline_style = "Unix"
use_small_heuristics = "Max"
```

---

## 3. Производительность

### Профилирование

| Инструмент | Когда |
|-----------|-------|
| **`perf record -F 999` + `cargo-flamegraph`** | CPU hotspots, syscall-профиль |
| **`heaptrack`** | Пики аллокаций, утечки |
| **`cargo instruments`** (macOS) | Time Profiler, Allocations |

### Аллокации

```rust
// dhat — heap profiler под --cfg dhat
#![cfg_attr(dhat, feature(allocator_api))]
#[cfg(dhat)]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

// — Избегание аллокаций —
// SmallVec<[T; N]> — N элементов на стеке, переход в heap при превышении
use smallvec::SmallVec;
let mut bufs: SmallVec<[ChunkMeta; 16]> = SmallVec::new();

// Cow — разделяемое владение с отложенным клонированием
// Арены — bumpalo / typed-arena для временны́х объектов
```

### Бенчмарки

```rust
// criterion — стабильный стандарт
use criterion::{black_box, Criterion};

fn bench_hash(c: &mut Criterion) {
    let data = vec![0u8; 1_000_000];
    c.bench_function("blake3_hash_1mb", |b| {
        b.iter(|| blake3::hash(black_box(&data)))
    });
}
```

- **`criterion`** — для регрессионных бенчмарков (стабильный)
- **`divan`** — современная альтернатива с красивым выводом (ночная)
- **`iai`** — instruction-counting (без флуктуаций, но только на x86_64)

### Правила выбора

| Структура | Когда |
|-----------|-------|
| `HashMap` / `HashSet` | Порядок не важен, ключ — хеш |
| `BTreeMap` / `BTreeSet` | Нужен ordered/sorted обход |
| `SmallVec<[T; K]>` | ≤K элементов в 95% случаев |
| `tinyvec::ArrayVec` | No-alloc, фикс. ёмкость |
| `boxcar` / `crossbeam-skiplist` | Concurrent map без блокировок |

### Unsafe — правила

```rust
// — Правильный unsafe —
// 1. SAFETY-комментарий с инвариантами
// 2. Минимальная область: одна операция, не блок
// 3. Паника — UB-safe
// 4. Miri-проверка (cargo +miri test)

/// # Safety
/// - `ptr` must be non-null, aligned, and point to a valid `ChunkMeta`
/// - Caller must guarantee exclusive access for the duration
pub unsafe fn process_chunk_metadata(ptr: *const ChunkMeta) -> u64 {
    unsafe { (*ptr).size }
}
```

Miri на CI: `cargo miri test` (но на nightly; медленно — только для `unsafe`-блоков).

---

## 4. CI/CD и Tooling

### cargo-deny (лицензии + advisory)

```bash
# deny.toml
[advisories]
db-path = "~/.cargo/advisory-db"
severity-threshold = "high"

[bans]
deny = ["duplicate"]

[licenses]
allow = ["MIT", "Apache-2.0", "ISC", "BSD-3-Clause"]
```

### CI-команды (GitHub Actions)

```yaml
- uses: taiki-e/install-action@v2
  with:
    tool: cargo-nextest,cargo-deny,cargo-llvm-cov,cargo-semver-checks

# В одну строку (несколько binary в одном install-action)
# taiki-e/install-action поддерживает список через запятую
```

| Инструмент | Назначение |
|-----------|-----------|
| `cargo-deny` | Лицензии + advisory в одном |
| `cargo-audit` | Дублирует advisory-часть deny (быстрее) |
| `cargo-semver-checks` | Проверка breaking change в API |
| `typos` | Поиск опечаток в коде |
| `cargo-machete` | Поиск неиспользуемых зависимостей |

### Cross-compilation

```nix
# flake.nix — добавление targets для ARM/aarch64
rustNightly.override {
  targets = [
    "x86_64-unknown-linux-gnu"
    "aarch64-unknown-linux-gnu"
    "x86_64-unknown-linux-musl"
  ];
}
```

---

## 5. Структура проекта

### Cargo workspace (когда несколько крейтов)

```toml
# Cargo.toml (workspace root)
[workspace]
members = ["crates/*"]
resolver = "2"
```

```
prsync/
├── Cargo.toml              # workspace root
├── src/                    # основной крейт (бинарник + библиотека)
│   ├── lib.rs              # публичный API, переэкспорт
│   ├── main.rs             # точка входа, тонкий dispatch
│   ├── cli/                # модули — внутренняя логика
│   ├── scan/
│   └── ...
├── crates/                 # опционально: вынос в отдельные крейты
│   ├── prsync-proto/       # wire protocol (отдельная версия)
│   └── prsync-hash/        # хеш-утилиты
└── tests/                  # интеграционные тесты
```

### Feature flags

```toml
[features]
default = ["tcp", "ssh"]
tcp = []
ssh = ["dep:ssh2"]
quic = ["dep:quinn"]
compat = ["dep:rsync_protocol"]
```

Меньше фич в ядре — меньше `unsafe` и unsafe-аудита.

### Документация

```bash
# rustdoc с примерами обязателен для pub API
cargo doc --no-deps --open

# cargo-readme — генерация README из rustdoc
# (не путать с cargo-rdme — другой инструмент)
```

```rust
/// Compute the rolling checksum (weak) for a block of data.
///
/// Compatible with rsync's `checksum1` algorithm.
///
/// # Example
/// ```
/// use prsync::hash::rolling_checksum;
/// let data = b"hello world";
/// let cksum = rolling_checksum::calc(data);
/// assert_ne!(cksum, 0);
/// ```
```

### Convention

- `src/lib.rs` — только re-exports, документ здесь архитектуру крейта
- `src/bin/` — если несколько бинарников (prsync, prsync-ctl)
- Модули — flat иерархия (`scan/chunker.rs`, не `scan/chunker/mod.rs`) для edition 2024

---

## 6. Безопасность

### Supply chain

```bash
# CI — обязательные шаги
cargo deny check advisories        # известные уязвимости
cargo deny check licenses          # совместимость лицензий (MIT/Apache-2.0)
cargo deny check bans              # дубли зависимостей
cargo audit                         # быстрая проверка advisory DB
```

### rustls вместо native-tls

```toml
[dependencies]
# Только rustls — никакой openssl в транспорте
rustls = { version = "0.23", features = ["ring"] }
rustls-pemfile = "2"
```

Если openssl нужен для совместимости (SSH): `ssh` feature gate с `dep:ssh2`.

### SAFETY комментарии

Каждый `unsafe` блок — `// SAFETY:` с инвариантами:
- Какие precondition проверены выше
- Почему вызов в этот момент безопасен
- Какие lifetime/ownership инварианты гарантированы

### `#![forbid(unsafe_code)]`

Где можно — в библиотечных крейтах без raw-производительности:

```rust
// crates/prsync-proto/src/lib.rs
#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
```

---

## Сводка для prsync

| Область | Что внедрить |
|---------|-------------|
| Тесты | `cargo-nextest` (runner), `insta` (snapshots CLI), `proptest` (chunk/checksum), `loom` (concurrency) |
| Покрытие | `cargo-llvm-cov` в CI, порог 80% ядро |
| Идиомы | edition 2024, let-else, if-let chains, AFIT для Transport, TAIT для hasher |
| SIMD | `std::simd` portable (nightly) — через `simd_detect.rs` |
| Бенчмарки | `criterion` (стаб) + `divan` (ночь) + `cargo-flamegraph` |
| CI | `cargo-deny`, `cargo-semver-checks`, `typos`, `cargo-machete` |
| Безопасность | `rustls` по умолчанию, `#![forbid(unsafe_code)]` в protocol crate, SAFETY на каждый `unsafe` |
| Профилировка | `perf` + `cargo-flamegraph` (CPU), `heaptrack` (heap), `dhat` (аллокации в тестах) |

**Литература:**

- [Rust 2024 Edition Guide](https://doc.rust-lang.org/nightly/edition-guide/rust-2024/) (nightly)
- [std::simd — Portable SIMD in Rust](https://doc.rust-lang.org/nightly/std/simd/index.html)
- [cargo-nextest — Next-generation test runner](https://nexte.st/)
- [cargo-deny — Cargo plugin for licenses and advisories](https://embarkstudios.github.io/cargo-deny/)
- [rustls — Modern TLS library](https://github.com/rustls/rustls)
- [cargo-llvm-cov — Source-based code coverage](https://github.com/taiki-e/cargo-llvm-cov)
- [Miri — Undefined behaviour checker](https://github.com/rust-lang/miri)
