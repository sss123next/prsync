# ⚠️ Дисклеймер (добавлен вручную, 2026-12-08)

Ниже — **машинный артефакт**, сгенерированный `--bench-suite` 2026-12-01 на
коммите `d9db299`. Он сохранён как данные, а не как спецификация, и к нему
относятся четыре факта:

1. **Формат устарел.** Нынешний `src/bench_suite/report.rs` пишет другую
   таблицу: две колонки пропускной способности (`wire` и `apparent`) и
   стандартное отклонение при `runs > 1`. Точку с точностью до колонок этим
   файлом текущий код уже не воспроизводит — перегенерация даст новый формат
   (`--bench-suite` дописывает секции, старый текст не переписывает).
2. **Аномальные строки.** В каждой конфигурации со сжатием (`lz4/1`, `zstd/3`)
   каждая вторая строка даёт `0.1–0.7 MB/s` при времени *меньшем*, чем у
   соседних прогонов, — это бракованные прогоны старого харнесса; колонка Error
   при этом пуста. Таких строк 35, они не означают коллапс сжатия и в
   сравнениях использоваться не должны.
3. **Замер — loopback-транспорт**, а не продакшн-синхронизация: `bench_suite`
   гоняет фреймы по TCP/TLS/QUIC внутри одной машины. Цифры `1000+ MB/s`
   описывают loopback, а не сеть.
4. **`(6 CPUs)` в шапке — не опечатка.** `nproc` на этой машине (Ryzen 9 5950X)
   честно отдаёт 6: процесс ограничен affinity/cgroup. Сравнения `p1/p2/p4`
   в таких условиях занижены и для многопоточных профилей нерепрезентативны.

Как получить актуальный отчёт:

```shell
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command \
  cargo run --release -- --bench-suite --bench-profile lan --bench-runs 3 --bench-validate
```

---


# Benchmark Report — 2026-12-01 20:18:21
**Commit:** `d9db299`
**System:** sss-desktop — 7.3.5 x86_64 — AMD Ryzen 9 5950X 16-Core Processor (6 CPUs)

## QUIC Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 83.9 MB/s (0.67 Gbps) | 0.763s |  |
| none | xxh128 | 1 | 64.00 MiB | 81.5 MB/s (0.65 Gbps) | 0.785s |  |
| none | xxh128 | 1 | 64.00 MiB | 80.1 MB/s (0.64 Gbps) | 0.799s |  |
| none | xxh128 | 2 | 64.00 MiB | 73.6 MB/s (0.59 Gbps) | 0.869s |  |
| none | xxh128 | 2 | 64.00 MiB | 81.6 MB/s (0.65 Gbps) | 0.785s |  |
| none | xxh128 | 2 | 64.00 MiB | 82.8 MB/s (0.66 Gbps) | 0.773s |  |
| none | xxh128 | 4 | 64.00 MiB | 70.5 MB/s (0.56 Gbps) | 0.907s |  |
| none | xxh128 | 4 | 64.00 MiB | 73.8 MB/s (0.59 Gbps) | 0.867s |  |
| none | xxh128 | 4 | 64.00 MiB | 80.0 MB/s (0.64 Gbps) | 0.800s |  |
| none | blake3 | 1 | 64.00 MiB | 81.5 MB/s (0.65 Gbps) | 0.785s |  |
| none | blake3 | 1 | 64.00 MiB | 87.3 MB/s (0.70 Gbps) | 0.734s |  |
| none | blake3 | 1 | 64.00 MiB | 81.0 MB/s (0.65 Gbps) | 0.790s |  |
| none | blake3 | 2 | 64.00 MiB | 85.8 MB/s (0.69 Gbps) | 0.746s |  |
| none | blake3 | 2 | 64.00 MiB | 72.5 MB/s (0.58 Gbps) | 0.882s |  |
| none | blake3 | 2 | 64.00 MiB | 83.5 MB/s (0.67 Gbps) | 0.766s |  |
| none | blake3 | 4 | 64.00 MiB | 82.9 MB/s (0.66 Gbps) | 0.772s |  |
| none | blake3 | 4 | 64.00 MiB | 72.8 MB/s (0.58 Gbps) | 0.880s |  |
| none | blake3 | 4 | 64.00 MiB | 72.2 MB/s (0.58 Gbps) | 0.887s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 66.3 MB/s (0.53 Gbps) | 0.969s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.425s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 70.4 MB/s (0.56 Gbps) | 0.913s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 82.6 MB/s (0.66 Gbps) | 0.778s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.357s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 83.4 MB/s (0.67 Gbps) | 0.771s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 80.4 MB/s (0.64 Gbps) | 0.799s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.424s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 78.5 MB/s (0.63 Gbps) | 0.818s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 80.3 MB/s (0.64 Gbps) | 0.800s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.370s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 80.9 MB/s (0.65 Gbps) | 0.795s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 76.6 MB/s (0.61 Gbps) | 0.839s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.431s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 74.5 MB/s (0.60 Gbps) | 0.863s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 78.1 MB/s (0.63 Gbps) | 0.822s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.386s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 83.7 MB/s (0.67 Gbps) | 0.768s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 82.7 MB/s (0.66 Gbps) | 0.774s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.106s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 76.5 MB/s (0.61 Gbps) | 0.837s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 80.3 MB/s (0.64 Gbps) | 0.797s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.088s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 69.2 MB/s (0.55 Gbps) | 0.926s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 70.8 MB/s (0.57 Gbps) | 0.904s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.093s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 82.0 MB/s (0.66 Gbps) | 0.781s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 88.4 MB/s (0.71 Gbps) | 0.724s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.101s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 75.3 MB/s (0.60 Gbps) | 0.850s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 83.9 MB/s (0.67 Gbps) | 0.763s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.104s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 75.7 MB/s (0.61 Gbps) | 0.846s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 69.7 MB/s (0.56 Gbps) | 0.918s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.129s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 74.4 MB/s (0.59 Gbps) | 0.861s |  |

## TCP Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 1863.2 MB/s (14.91 Gbps) | 0.034s |  |
| none | xxh128 | 1 | 64.00 MiB | 2324.3 MB/s (18.59 Gbps) | 0.028s |  |
| none | xxh128 | 1 | 64.00 MiB | 2482.6 MB/s (19.86 Gbps) | 0.026s |  |
| none | xxh128 | 2 | 64.00 MiB | 2221.9 MB/s (17.78 Gbps) | 0.029s |  |
| none | xxh128 | 2 | 64.00 MiB | 3599.6 MB/s (28.80 Gbps) | 0.018s |  |
| none | xxh128 | 2 | 64.00 MiB | 2490.8 MB/s (19.93 Gbps) | 0.026s |  |
| none | xxh128 | 4 | 64.00 MiB | 2051.5 MB/s (16.41 Gbps) | 0.031s |  |
| none | xxh128 | 4 | 64.00 MiB | 2770.7 MB/s (22.17 Gbps) | 0.023s |  |
| none | xxh128 | 4 | 64.00 MiB | 1782.3 MB/s (14.26 Gbps) | 0.036s |  |
| none | blake3 | 1 | 64.00 MiB | 1471.0 MB/s (11.77 Gbps) | 0.044s |  |
| none | blake3 | 1 | 64.00 MiB | 3441.6 MB/s (27.53 Gbps) | 0.019s |  |
| none | blake3 | 1 | 64.00 MiB | 2137.3 MB/s (17.10 Gbps) | 0.030s |  |
| none | blake3 | 2 | 64.00 MiB | 1761.7 MB/s (14.09 Gbps) | 0.036s |  |
| none | blake3 | 2 | 64.00 MiB | 2502.5 MB/s (20.02 Gbps) | 0.026s |  |
| none | blake3 | 2 | 64.00 MiB | 1504.2 MB/s (12.03 Gbps) | 0.043s |  |
| none | blake3 | 4 | 64.00 MiB | 2123.0 MB/s (16.98 Gbps) | 0.030s |  |
| none | blake3 | 4 | 64.00 MiB | 2944.4 MB/s (23.56 Gbps) | 0.022s |  |
| none | blake3 | 4 | 64.00 MiB | 1887.3 MB/s (15.10 Gbps) | 0.034s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 355.5 MB/s (2.84 Gbps) | 0.181s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.408s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 327.3 MB/s (2.62 Gbps) | 0.196s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 325.0 MB/s (2.60 Gbps) | 0.198s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.390s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 304.0 MB/s (2.43 Gbps) | 0.211s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 331.1 MB/s (2.65 Gbps) | 0.194s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.363s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 307.7 MB/s (2.46 Gbps) | 0.209s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 327.0 MB/s (2.62 Gbps) | 0.196s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.388s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 338.7 MB/s (2.71 Gbps) | 0.190s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 399.1 MB/s (3.19 Gbps) | 0.161s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.313s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 388.9 MB/s (3.11 Gbps) | 0.165s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 397.9 MB/s (3.18 Gbps) | 0.162s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.413s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 371.4 MB/s (2.97 Gbps) | 0.173s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 369.6 MB/s (2.96 Gbps) | 0.173s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.058s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 380.5 MB/s (3.04 Gbps) | 0.168s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 413.1 MB/s (3.30 Gbps) | 0.155s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.053s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 450.2 MB/s (3.60 Gbps) | 0.142s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 415.1 MB/s (3.32 Gbps) | 0.154s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.062s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 459.4 MB/s (3.68 Gbps) | 0.139s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 415.6 MB/s (3.33 Gbps) | 0.154s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.072s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 479.7 MB/s (3.84 Gbps) | 0.133s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 413.8 MB/s (3.31 Gbps) | 0.155s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.065s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 388.0 MB/s (3.10 Gbps) | 0.165s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 407.7 MB/s (3.26 Gbps) | 0.157s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.048s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 355.2 MB/s (2.84 Gbps) | 0.180s |  |

## TLS Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 1047.8 MB/s (8.38 Gbps) | 0.061s |  |
| none | xxh128 | 1 | 64.00 MiB | 1083.2 MB/s (8.67 Gbps) | 0.059s |  |
| none | xxh128 | 1 | 64.00 MiB | 875.5 MB/s (7.00 Gbps) | 0.073s |  |
| none | xxh128 | 2 | 64.00 MiB | 1019.9 MB/s (8.16 Gbps) | 0.063s |  |
| none | xxh128 | 2 | 64.00 MiB | 1123.8 MB/s (8.99 Gbps) | 0.057s |  |
| none | xxh128 | 2 | 64.00 MiB | 1136.1 MB/s (9.09 Gbps) | 0.056s |  |
| none | xxh128 | 4 | 64.00 MiB | 1018.3 MB/s (8.15 Gbps) | 0.063s |  |
| none | xxh128 | 4 | 64.00 MiB | 1379.5 MB/s (11.04 Gbps) | 0.046s |  |
| none | xxh128 | 4 | 64.00 MiB | 1188.3 MB/s (9.51 Gbps) | 0.054s |  |
| none | blake3 | 1 | 64.00 MiB | 1157.8 MB/s (9.26 Gbps) | 0.055s |  |
| none | blake3 | 1 | 64.00 MiB | 1419.5 MB/s (11.36 Gbps) | 0.045s |  |
| none | blake3 | 1 | 64.00 MiB | 1077.4 MB/s (8.62 Gbps) | 0.059s |  |
| none | blake3 | 2 | 64.00 MiB | 1158.3 MB/s (9.27 Gbps) | 0.055s |  |
| none | blake3 | 2 | 64.00 MiB | 1311.4 MB/s (10.49 Gbps) | 0.049s |  |
| none | blake3 | 2 | 64.00 MiB | 1020.1 MB/s (8.16 Gbps) | 0.063s |  |
| none | blake3 | 4 | 64.00 MiB | 803.4 MB/s (6.43 Gbps) | 0.080s |  |
| none | blake3 | 4 | 64.00 MiB | 1193.7 MB/s (9.55 Gbps) | 0.054s |  |
| none | blake3 | 4 | 64.00 MiB | 994.4 MB/s (7.95 Gbps) | 0.064s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 232.3 MB/s (1.86 Gbps) | 0.277s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.408s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 272.4 MB/s (2.18 Gbps) | 0.236s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 271.7 MB/s (2.17 Gbps) | 0.237s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.383s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 263.8 MB/s (2.11 Gbps) | 0.244s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 245.6 MB/s (1.97 Gbps) | 0.262s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.425s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 258.9 MB/s (2.07 Gbps) | 0.248s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 264.8 MB/s (2.12 Gbps) | 0.243s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.370s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 286.9 MB/s (2.30 Gbps) | 0.224s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 266.1 MB/s (2.13 Gbps) | 0.241s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.402s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 261.4 MB/s (2.09 Gbps) | 0.246s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 294.2 MB/s (2.35 Gbps) | 0.218s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.445s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 276.6 MB/s (2.21 Gbps) | 0.232s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 314.0 MB/s (2.51 Gbps) | 0.204s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.090s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 370.6 MB/s (2.96 Gbps) | 0.173s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 345.2 MB/s (2.76 Gbps) | 0.185s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.057s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 284.8 MB/s (2.28 Gbps) | 0.225s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 345.1 MB/s (2.76 Gbps) | 0.185s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.061s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 299.1 MB/s (2.39 Gbps) | 0.214s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 304.1 MB/s (2.43 Gbps) | 0.211s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.061s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 345.9 MB/s (2.77 Gbps) | 0.185s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 313.2 MB/s (2.51 Gbps) | 0.204s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.062s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 331.4 MB/s (2.65 Gbps) | 0.193s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 353.1 MB/s (2.82 Gbps) | 0.181s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.079s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 356.9 MB/s (2.85 Gbps) | 0.179s |  |

