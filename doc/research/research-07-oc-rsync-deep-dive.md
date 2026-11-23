# oc-rsync (oferchen/rsync) — Deep Dive

**Date:** 2026-11-23
**Repo:** github.com/oferchen/rsync
**Binary name:** `oc-rsync` (ставится рядом с системным rsync без конфликта)

---

## 1. Общие сведения

| Метрика | Значение |
|---------|----------|
| **Язык** | Rust (edition 2021) |
| **Лицензия** | GPL-3.0 |
| **Коммитов** | **4,813** |
| **Последний релиз** | **v0.6.4** (2026-07-18). v0.6.5-rc1 в работе (ноябрь 2026) |
| **Open Issues** | 270 (активно) |
| **Open PRs** | 2 (только collaborators могут создавать PR) |
| **Workspace crates** | **24** |
| **CI checks** | 16 обязательных |
| **RepoGrade** | **A (93/100)** — top 8% из 5,156 оценённых репозиториев |
| **Документация** | 96/100 |
| **Engineering** | 92/100 |
| **Здоровье** | 91/100 |

---

## 2. Цели проекта

> «rsync re-implemented in Rust. The reference version is upstream rsync 3.5.2. oc-rsync speaks protocols 28 through 33 and aims to be a **drop-in replacement**.»

Ключевые принципы:
1. **100% совместимость** с rsync — поведение, опции, протокол
2. **Drop-in replacement** — бинарник `oc-rsync` ставится рядом с системным rsync
3. **Reference version** — отслеживает rsync 3.5.2
4. **Безопасность** — per-CVE audit в SECURITY.md, unsafe confined к FFI/SIMD крейтам
5. **Мультиплатформа** — Linux Tier 1, macOS Tier 1, Windows Tier 2
6. **Не ставит целью** — производительность, параллелизация, FastCDC

---

## 3. Реализованный функционал

### Транспорты
| Режим | Статус |
|-------|--------|
| Local (локальное копирование) | ✅ |
| SSH (user@host:path) | ✅ |
| Daemon push/pull (rsync://host/module) | ✅ |
| Daemon over remote shell (host::module) | ✅ |
| QUIC transport (опционально, BBR congestion control) | ✅ |
| Embedded SSH client (`ssh://` operands) | ✅ |

### Алгоритмы
| Компонент | Статус | Детали |
|-----------|--------|--------|
| **Delta** | ✅ | Rolling checksum + strong checksum, block matching (классический rsync) |
| **Checksums** | ✅ | MD4, MD5, XXH3/XXH128 с SIMD (AVX2, SSE2, NEON) |
| **Compression** | ✅ | zlib (zlib-ng SIMD), zstd (zstdmt опционально), lz4 |
| **Чанкинг** | ❌ | **Нет FastCDC/CDC** — классический фиксированный block size |

### Протоколы
| Protocol | Upstream версии | Статус |
|----------|----------------|--------|
| 33 | 3.5.1–3.5.2 | ✅ Full support (default) |
| 32 | 3.4.x, 3.5.0 | ✅ Full support |
| 31 | 3.1.x–3.3.x | ✅ Full support |
| 30 | 3.0.x | ✅ Full support |
| 29 | 2.6.4–2.6.9 | ✅ Full support |
| 28 | 2.6.1–2.6.3 | ✅ Full support |
| ≤27 | ≤2.5.x | ❌ Not supported |

### CLI опции (rsync-совместимость)
| Группа | Статус |
|--------|--------|
| Основные (-a, -v, -z, -r, -R, -u, -n, -q, -P, -h, -i, -c, -o, -g, -t, -l, -D, -S, -H, -A, -X) | ✅ |
| Удаление (--delete, --delete-before, --delete-during, --delete-after, --delete-delay, --delete-excluded) | ✅ |
| Фильтры (--filter, --exclude, --include, --exclude-from, --include-from, --files-from, .rsync-filter) | ✅ |
| Reference dirs (--compare-dest, --link-dest, --copy-dest) | ✅ |
| Сжатие (--compress, --compress-level, --compress-choice, --compress-threads) | ✅ |
| Батч (--write-batch, --read-batch) | ✅ |
| Метаморфозы (--delay-updates, --inplace, --partial, --partial-dir, --iconv, fuzzy) | ✅ |
| Path confinement (--confine-root, --drop-D, --insecure-links) | ✅ |
| Daemon (--daemon, --config, --address, --port, --no-detach) | ✅ |
| I/O (--io-uring, --no-io-uring, --bwlimit, --timeout) | ✅ |
| Новое в 3.5.x (--nice, --delay-symlinks, --human-readable динамический) | ✅ |

### I/O бекенды
| Бекенд | Платформа | Статус |
|--------|-----------|--------|
| `io_uring` (read/write/send_zc) | Linux 5.6+ | ✅ Default (probe + fallback) |
| `copy_file_range` | Linux | ✅ |
| `clonefile` / `fcopyfile` | macOS | ✅ |
| `IOCP` file I/O | Windows | ✅ |
| `vmsplice` + `splice(2)` | Linux | 🧪 Experimental |
| `RWF_DONTCACHE` | Linux 6.14+ | 🧪 Experimental |
| `TransmitFile()` | Windows | 🧪 Experimental |

---

## 4. Code Quality

### RepoGrade: A (93/100)

| Категория | Оценка | Комментарий |
|-----------|--------|-------------|
| **Documentation** | **96** | README, contributing guide, CHANGELOG — всё на месте |
| **Engineering** | **92** | Clippy, rustfmt в CI, тесты |
| **Health** | **91** | Lockfile, .gitignore, лицензия |
| CI/CD | **72** | Единственная слабая зона (14pt из 100 → 72, много CI конфигов) |

### Структура кода (24 workspace crates)

```
crates/
├── apple-fs/       — macOS AppleDouble resource forks
├── bandwidth/      — Bandwidth limiter / token bucket
├── batch/          — Batch mode (--write-batch / --read-batch)
├── branding/       — Version strings, branding
├── checksums/      — Hash algorithms (MD4, MD5, XXH3)
├── cli/            — CLI argument parsing (полная rsync-совместимость)
├── compress/       — Compression codecs (zlib, zstd, lz4)
├── core/           — Core types, wire codecs
├── daemon/         — Daemon mode (auth, modules, chroot, syslog)
├── embedding/      — Library embedding API
├── engine/         — Transfer engine (pipeline, threads, work queue)
├── fast_io/        — I/O backends (io_uring, mmap, splice, etc.)
├── filters/        — Filter/exclude/include rules
├── logging-sink/   — Logging backend
├── logging/        — Logging implementation
├── matching/       — Delta matching engine (rolling + strong checksums)
├── metadata/       — File metadata (perms, timestamps, ACLs, xattrs)
├── platform/       — Platform-specific code
├── protocol/       — Wire protocol (frame codec, negotiation, versions 28-33)
├── rsync_io/       — Async I/O bridging
├── signature/      — File signature generation
├── test-support/   — Test helpers
├── transfer/       — Transfer orchestration
└── windows-gnu-eh/ — Windows exception handling
```

**Оценка архитектуры:**
- Чёткое разделение на 24 крейта — каждый отвечает за одну функциональность
- Feature gates на каждый компонент (zstd, lz4, async, embedded-ssh, parallel, etc.)
- Experimental features отделены от stable
- `fast_io` крейт — хороший референс для нашего `src/io/`

### CI/CD (16 обязательных checks)
- `fmt + clippy`
- `nextest (stable)` — Linux, macOS, Windows
- `Interop with upstream rsync` — матрица совместимости
- `unsafe-safety-comment-audit` — проверка SAFETY-комментариев
- `rustdoc links` — проверка ссылок в документации
- 8 прогонов upstream testsuite (включая root и TCP)
- SSH throughput benchmark (не обязательный)

---

## 5. Что oc-rsync НЕ ДЕЛАЕТ (разрывы с prsync)

| Возможность | oc-rsync | prsync (наш план) |
|-------------|----------|-------------------|
| **Content-Defined Chunking** | ❌ классический rolling checksum | ✅ FastCDC |
| **Параллельный delta scan** | ❌ однопоточный (как rsync) | ✅ N потоков сканер/хешер |
| **Параллельные transfer streams** | ❌ | ✅ K параллельных стримов |
| **SIMD acceleration** | только xxhash-rust (compile-time) | ✅ std::simd + raw-cpuid runtime dispatch |
| **Default hash** | MD5/XXH3 (по согласованию) | ✅ xxh128 (AVX2 ~59 GB/s) |
| **Default compression** | zlib-ng | ✅ zstd -1 |
| **Focus** | 100% совместимость | 🔥 **максимальная скорость на 10G+** |
| **Multi-threaded compression** | через feature flag (zstdmt) | ✅ из коробки (zstd + lz4 v1.11.0 MT) |

---

## 6. Что мы можем взять из oc-rsync

### Для Phase 3 (Rsync-совместимость) — критически важно

| Компонент oc-rsync | Как использовать |
|-------------------|-----------------|
| **CLI parser** (`crates/cli/`) | Reference для --rsync-compat парсера. Полная таблица опций rsync 3.5.2 |
| **Wire protocol** (`crates/protocol/`) | Кодеки протокола 28-33, negotiation sequence, frame format |
| **Delta matching** (`crates/matching/`) | Rolling checksum + strong checksum engine для compat режима |
| **Compression negotiation** (`crates/compress/`) | Zlib/zstd/lz4 — как согласовывать с rsync-пиром |
| **Interop test matrix** (`tools/ci/run_interop.sh`) | Как тестировать совместимость с upstream rsync |
| **Upstream testsuite integration** | Как гонять rsync 3.5.2 testsuite против своей имплементации |
| **Daemon protocol** (`crates/daemon/`) | Rsync daemon auth, modules, chroot — если нужно |

### Для Phase 2 (Network) — полезно

| Компонент oc-rsync | Как использовать |
|-------------------|-----------------|
| **QUIC transport** | ALPN `rsync`, BBR congestion control, certificate requirements |
| **io_uring backend** (`crates/fast_io/`) | Probe + fallback, per-opcode kernel floor таблица |
| **SEND_ZC** | Zero-copy send через io_uring |

### Для инфраструктуры — можно скопировать подход

| Практика oc-rsync | Для нас |
|-------------------|---------|
| Feature gates для каждого транспорта | Уже в плане (native/tls/ssh/quic/compat) |
| `unsafe-safety-comment-audit` в CI | Добавить в PR checklist |
| Экспериментальные features под флагами | Для io_uring, QUIC, vmsplice |
| Per-CVE audit в SECURITY.md | Внедрить |
| Upstream testsuite как gate | Для compat-режима — must have |
| Interop matrix CI | Для compat-режима |

---

## 7. Community Feedback

### Arch Linux Forums
Пользователь oferchen опубликовал анонс v0.6.4 (2026-07-18) на Arch Linux BBS. Проект был тепло принят как pure Rust альтернатива rsync. Основной тон — одобрение drop-in совместимости.

### Общий настрой сообщества
- Проект **не пытается** быть быстрее rsync — это корректная Rust-имплементация
- Основная ценность: memory safety + возможность аудита кода
- 270 открытых issues — свидетельство активной разработки, не багов
- v0.6.5 release gate issues (с ноября 2026) показывают **зрелый процесс релиза**:
  - Release mechanics
  - Documentation and changelog
  - Release candidate validation
  - Performance gate
  - Correctness blockers
  - Security
  - Windows Tier 1
  - Parallel checksums / delta
  - QUIC transport

---

## 8. Выводы для prsync

### Ключевой инсайт
oc-rsync и prsync **не конкуренты, а комплементарные проекты**. oc-rsync решает задачу «rsync в Rust, 1:1 совместимость». prsync решает «rsync-подобный инструмент, в 10x быстрее на быстрых линках».

### Стратегия заимствования
1. **Phase 3 не начинать без глубокого изучения oc-rsync.** Клонировать, собрать, почитать `crates/cli/`, `crates/protocol/`, `crates/matching/`.
2. **Не копировать код** (GPL-3.0 vs наша MIT/Apache-2.0), но **использовать как reference** — архитектура, последовательности пакетов, тестовые матрицы.
3. **Feature gate система** — скопировать подход: default features = stable, experimental под флагами. У нас уже заложено в плане.
4. **Unsafe-аудит** — их `unsafe-safety-comment-audit` CI job — хорошая практика для нас.
5. **Interop testsuite** — их матрица (protocol 28-33 × разные версии rsync) — must have для нашего compat режима.
