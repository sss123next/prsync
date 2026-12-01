# План: Бенчмаркинг, автотюнинг, дисковый I/O и комбинаторное тестирование

## Общая архитектура

```
prsync
├── src/bench_suite/      ← NEW: полный матричный бенчмарк
│   ├── mod.rs            — orchestrator: запускает все комбинации
│   ├── runner.rs         — запуск одного теста (send+receive loopback)
│   ├── profile.rs        — профили под задачи (fast, balanced, max-compress…)
│   └── report.rs         — генерация отчёта (JSON + Markdown)
├── src/tuner/            ← NEW: автотюнинг
│   ├── mod.rs            — точка входа: probe → calculate → apply
│   ├── probe.rs          — замер single-connection throughput
│   ├── link_speed.rs     — определение скорости линка (ethtool, iperf, sysfs)
│   └── calc.rs           — расчёт числа соединений под target speed
├── src/io/profiler.rs    ← NEW: профилирование дискового I/O
│   └── profiles/         — SATA HDD, SATA SSD, NVMe профили
└── src/io/adaptive.rs    ← NEW: runtime-выбор стратегии чтения/записи
```

## Этапы реализации

### Phase 1: Матричный бенчмарк-сьют

Создать модуль `bench_suite`, который перебирает все комбинации:

**Измеряемые оси:**
- Transport: TCP, TLS, QUIC (через `ConnType`)
- Compression: none, lz4 l1, lz4 l6, zstd l1, zstd l3, zstd l6
- Hashing: xxh128, blake3
- Parallel connections: 1, 2, 4, 8, 16
- File sizes: 64 MiB, 512 MiB, 1 GiB
- Data patterns: random, zeroes, text (enwik8 sample)

**Вывод:** JSON + Markdown report, append к `bench_report.md`

**Реализация:**
1. `bench_suite/runner.rs` — функция `run_single(config) → BenchResult`
   - Создаёт временный файл детерминированных данных
   - Открывает TCP listener + sender в том же процессе (loopback)
   - Измеряет throughput, latency, CPU утилизацию
2. `bench_suite/mod.rs` — перебирает матрицу, собирает результаты
3. `bench_suite/report.rs` — форматирует вывод
4. Интеграция в CLI через `--bench-suite` флаг

### Phase 2: Автотюнинг числа соединений

1. `tuner/probe.rs` — probe_single_throughput()
   - Открывает одно TCP-соединение
   - Передаёт 64 MiB случайных данных
   - Замеряет throughput (MB/s)
   - Делает это 3 раза, берёт медиану

2. `tuner/link_speed.rs` — detect_link_speed()
   - Пытается прочитать скорость из ethtool
   - Fallback: `/sys/class/net/<iface>/speed`
   - Fallback: спросить пользователя (`--target-speed`)
   - Fallback: 1 Gbps

3. `tuner/calc.rs` — calc_optimal_connections(single_speed, link_speed, cpu_cores)
   - `target_per_connection = single_speed * 0.8` (80% от измеренной, запас)
   - `required_connections = ceil(link_speed / target_per_connection)`
   - Ограничение сверху: `min(required, cpu_cores * 2, 32)`
   - Возвращает оптимальное число соединений

4. Интеграция: вызов probe в начале `main()`, замена `--parallel` если не указан явно

### Phase 3: Дисковое I/O профилирование

1. Исследовать и реализовать профили:
   - **SATA HDD** (~150+ MB/s seq): крупные блоки (1-4 MiB), min_seq_read_size=1M, избегать random I/O
   - **SATA SSD** (~500 MB/s read, ~100-150 MB/s write sustained): баланс seq/random, буфер 256K-1M
   - **NVMe SSD** (3+ GB/s): минимальный тюнинг, буфер 64K-256K

2. `io/profiler.rs`:
   - Определение типа носителя через sysfs (`/sys/block/<dev>/queue/rotational`)
   - Краткий бенчмарк при монтировании (seq read speed)
   - Выбор оптимального профиля

3. Параметры профиля:
   - `read_batch_size` — размер блока чтения из mmap
   - `write_batch_size` — размер блока записи в PositionalWriter
   - `write_coalesce` — объединять ли мелкие записи
   - `prefetch_pages` — сколько страниц prefetch
   - `direct_io` — использовать ли O_DIRECT

### Phase 4: Комбинаторное тестирование

1. Тест всех комбинаций compression + hash + transport:
   - Проверка корректности (roundtrip: send→receive, сравнение файлов)
   - Измерение throughput, CPU usage, memory

2. Профили под задачи:
   - **fast** — TCP, no compression, xxh128, 4 parallel
   - **balanced** — TCP, lz4 l1, xxh128, 2 parallel
   - **secure** — TLS, zstd l3, blake3, 1 parallel
   - **lossy** — QUIC, lz4 l1, xxh128, 1 parallel
   - **max-compress** — TLS, zstd l9, blake3, 1 parallel
   - **local** — TCP, no compression, xxh128, 8 parallel (NVMe→NVMe)

3. Симуляции:
   - Крупный файл: 1 GiB, 4 GiB (в tmpfs)
   - Много мелких: 10,000 файлов по 64 KiB
   - Смешанная нагрузка: 1 GiB + 10,000 мелких

## Порядок выполнения

```
Phase 1.1: Создать bench_suite/mod.rs + runner.rs (базовый каркас)
Phase 1.2: Реализовать report.rs (JSON + Markdown)
Phase 1.3: Запустить полную матрицу, сохранить отчёт
---
Phase 2.1: Создать tuner/ модуль с probe, link_speed, calc
Phase 2.2: Интегрировать автотюнинг в main.rs
Phase 2.3: Проверить корректность расчётов
---
Phase 3.1: Исследовать и реализовать io/profiler.rs
Phase 3.2: Интегрировать профилирование в pipeline
Phase 3.3: Проверить на разных носителях (если доступны)
---
Phase 4.1: Реализовать profile.rs (predefined profiles)
Phase 4.2: Симуляции крупных/мелких файлов
Phase 4.3: Итоговый отчёт
```

Каждый подэтап завершается коммитом с работающими тестами.
