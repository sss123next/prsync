

# Benchmark Report — 2026-12-01 19:30:46
**Commit:** `213bfef`
**System:** sss-desktop — 7.3.5 x86_64 — AMD Ryzen 9 5950X 16-Core Processor (6 CPUs)

## QUIC Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 89.8 MB/s (0.72 Gbps) | 0.713s |  |
| none | xxh128 | 1 | 64.00 MiB | 90.2 MB/s (0.72 Gbps) | 0.709s |  |
| none | xxh128 | 1 | 64.00 MiB | 87.9 MB/s (0.70 Gbps) | 0.728s |  |
| none | xxh128 | 2 | 64.00 MiB | 91.1 MB/s (0.73 Gbps) | 0.702s |  |
| none | xxh128 | 2 | 64.00 MiB | 90.5 MB/s (0.72 Gbps) | 0.707s |  |
| none | xxh128 | 2 | 64.00 MiB | 90.6 MB/s (0.72 Gbps) | 0.706s |  |
| none | xxh128 | 4 | 64.00 MiB | 87.6 MB/s (0.70 Gbps) | 0.730s |  |
| none | xxh128 | 4 | 64.00 MiB | 90.7 MB/s (0.73 Gbps) | 0.706s |  |
| none | xxh128 | 4 | 64.00 MiB | 91.2 MB/s (0.73 Gbps) | 0.702s |  |
| none | blake3 | 1 | 64.00 MiB | 90.7 MB/s (0.73 Gbps) | 0.706s |  |
| none | blake3 | 1 | 64.00 MiB | 89.2 MB/s (0.71 Gbps) | 0.718s |  |
| none | blake3 | 1 | 64.00 MiB | 90.6 MB/s (0.72 Gbps) | 0.706s |  |
| none | blake3 | 2 | 64.00 MiB | 93.5 MB/s (0.75 Gbps) | 0.684s |  |
| none | blake3 | 2 | 64.00 MiB | 87.8 MB/s (0.70 Gbps) | 0.729s |  |
| none | blake3 | 2 | 64.00 MiB | 87.8 MB/s (0.70 Gbps) | 0.729s |  |
| none | blake3 | 4 | 64.00 MiB | 89.9 MB/s (0.72 Gbps) | 0.712s |  |
| none | blake3 | 4 | 64.00 MiB | 89.9 MB/s (0.72 Gbps) | 0.712s |  |
| none | blake3 | 4 | 64.00 MiB | 92.2 MB/s (0.74 Gbps) | 0.694s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 89.7 MB/s (0.72 Gbps) | 0.717s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.326s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 90.4 MB/s (0.72 Gbps) | 0.711s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 88.7 MB/s (0.71 Gbps) | 0.724s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.320s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 90.5 MB/s (0.72 Gbps) | 0.710s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 93.3 MB/s (0.75 Gbps) | 0.689s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.315s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 91.0 MB/s (0.73 Gbps) | 0.706s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 87.9 MB/s (0.70 Gbps) | 0.731s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.316s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 91.8 MB/s (0.73 Gbps) | 0.700s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 89.7 MB/s (0.72 Gbps) | 0.717s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.318s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 90.1 MB/s (0.72 Gbps) | 0.713s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 92.4 MB/s (0.74 Gbps) | 0.695s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.317s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 91.5 MB/s (0.73 Gbps) | 0.702s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 91.4 MB/s (0.73 Gbps) | 0.701s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.077s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 90.3 MB/s (0.72 Gbps) | 0.709s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 89.1 MB/s (0.71 Gbps) | 0.718s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.077s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 88.7 MB/s (0.71 Gbps) | 0.722s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 86.7 MB/s (0.69 Gbps) | 0.738s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.076s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 91.0 MB/s (0.73 Gbps) | 0.704s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 89.3 MB/s (0.71 Gbps) | 0.717s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.077s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 89.9 MB/s (0.72 Gbps) | 0.712s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 90.5 MB/s (0.72 Gbps) | 0.708s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.077s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 90.5 MB/s (0.72 Gbps) | 0.707s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 90.7 MB/s (0.73 Gbps) | 0.706s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.076s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 89.9 MB/s (0.72 Gbps) | 0.712s |  |

## TCP Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 2581.8 MB/s (20.65 Gbps) | 0.025s |  |
| none | xxh128 | 1 | 64.00 MiB | 2345.7 MB/s (18.77 Gbps) | 0.027s |  |
| none | xxh128 | 1 | 64.00 MiB | 2563.1 MB/s (20.50 Gbps) | 0.025s |  |
| none | xxh128 | 2 | 64.00 MiB | 2554.5 MB/s (20.44 Gbps) | 0.025s |  |
| none | xxh128 | 2 | 64.00 MiB | 2706.5 MB/s (21.65 Gbps) | 0.024s |  |
| none | xxh128 | 2 | 64.00 MiB | 1992.4 MB/s (15.94 Gbps) | 0.032s |  |
| none | xxh128 | 4 | 64.00 MiB | 2267.2 MB/s (18.14 Gbps) | 0.028s |  |
| none | xxh128 | 4 | 64.00 MiB | 2557.6 MB/s (20.46 Gbps) | 0.025s |  |
| none | xxh128 | 4 | 64.00 MiB | 1863.4 MB/s (14.91 Gbps) | 0.034s |  |
| none | blake3 | 1 | 64.00 MiB | 2432.3 MB/s (19.46 Gbps) | 0.026s |  |
| none | blake3 | 1 | 64.00 MiB | 2604.7 MB/s (20.84 Gbps) | 0.025s |  |
| none | blake3 | 1 | 64.00 MiB | 2115.0 MB/s (16.92 Gbps) | 0.030s |  |
| none | blake3 | 2 | 64.00 MiB | 2474.6 MB/s (19.80 Gbps) | 0.026s |  |
| none | blake3 | 2 | 64.00 MiB | 2598.4 MB/s (20.79 Gbps) | 0.025s |  |
| none | blake3 | 2 | 64.00 MiB | 2557.3 MB/s (20.46 Gbps) | 0.025s |  |
| none | blake3 | 4 | 64.00 MiB | 2135.8 MB/s (17.09 Gbps) | 0.030s |  |
| none | blake3 | 4 | 64.00 MiB | 2427.5 MB/s (19.42 Gbps) | 0.026s |  |
| none | blake3 | 4 | 64.00 MiB | 2005.1 MB/s (16.04 Gbps) | 0.032s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 313.0 MB/s (2.50 Gbps) | 0.205s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.435s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 321.6 MB/s (2.57 Gbps) | 0.200s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 341.5 MB/s (2.73 Gbps) | 0.188s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.435s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 350.7 MB/s (2.81 Gbps) | 0.183s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 349.0 MB/s (2.79 Gbps) | 0.184s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.399s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 332.1 MB/s (2.66 Gbps) | 0.193s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 323.4 MB/s (2.59 Gbps) | 0.199s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.426s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 328.8 MB/s (2.63 Gbps) | 0.195s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 335.9 MB/s (2.69 Gbps) | 0.191s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.382s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 318.6 MB/s (2.55 Gbps) | 0.202s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 350.1 MB/s (2.80 Gbps) | 0.184s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.6 MB/s (0.01 Gbps) | 0.404s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 319.1 MB/s (2.55 Gbps) | 0.201s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 442.3 MB/s (3.54 Gbps) | 0.145s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.056s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 477.1 MB/s (3.82 Gbps) | 0.134s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 414.9 MB/s (3.32 Gbps) | 0.154s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.065s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 420.8 MB/s (3.37 Gbps) | 0.152s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 387.7 MB/s (3.10 Gbps) | 0.165s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.052s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 395.5 MB/s (3.16 Gbps) | 0.162s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 492.0 MB/s (3.94 Gbps) | 0.130s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.058s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 503.9 MB/s (4.03 Gbps) | 0.127s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 450.4 MB/s (3.60 Gbps) | 0.142s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.074s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 411.5 MB/s (3.29 Gbps) | 0.156s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 435.3 MB/s (3.48 Gbps) | 0.147s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.089s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 412.0 MB/s (3.30 Gbps) | 0.155s |  |

## TLS Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 1160.2 MB/s (9.28 Gbps) | 0.055s |  |
| none | xxh128 | 1 | 64.00 MiB | 1134.5 MB/s (9.08 Gbps) | 0.056s |  |
| none | xxh128 | 1 | 64.00 MiB | 1025.0 MB/s (8.20 Gbps) | 0.062s |  |
| none | xxh128 | 2 | 64.00 MiB | 1044.8 MB/s (8.36 Gbps) | 0.061s |  |
| none | xxh128 | 2 | 64.00 MiB | 986.1 MB/s (7.89 Gbps) | 0.065s |  |
| none | xxh128 | 2 | 64.00 MiB | 1084.2 MB/s (8.67 Gbps) | 0.059s |  |
| none | xxh128 | 4 | 64.00 MiB | 1164.7 MB/s (9.32 Gbps) | 0.055s |  |
| none | xxh128 | 4 | 64.00 MiB | 959.3 MB/s (7.67 Gbps) | 0.067s |  |
| none | xxh128 | 4 | 64.00 MiB | 1154.0 MB/s (9.23 Gbps) | 0.055s |  |
| none | blake3 | 1 | 64.00 MiB | 820.0 MB/s (6.56 Gbps) | 0.078s |  |
| none | blake3 | 1 | 64.00 MiB | 1379.4 MB/s (11.04 Gbps) | 0.046s |  |
| none | blake3 | 1 | 64.00 MiB | 896.3 MB/s (7.17 Gbps) | 0.071s |  |
| none | blake3 | 2 | 64.00 MiB | 938.7 MB/s (7.51 Gbps) | 0.068s |  |
| none | blake3 | 2 | 64.00 MiB | 994.6 MB/s (7.96 Gbps) | 0.064s |  |
| none | blake3 | 2 | 64.00 MiB | 688.8 MB/s (5.51 Gbps) | 0.093s |  |
| none | blake3 | 4 | 64.00 MiB | 899.5 MB/s (7.20 Gbps) | 0.071s |  |
| none | blake3 | 4 | 64.00 MiB | 1057.8 MB/s (8.46 Gbps) | 0.061s |  |
| none | blake3 | 4 | 64.00 MiB | 968.5 MB/s (7.75 Gbps) | 0.066s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 265.4 MB/s (2.12 Gbps) | 0.242s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.383s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 255.6 MB/s (2.05 Gbps) | 0.251s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 310.8 MB/s (2.49 Gbps) | 0.207s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.430s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 287.9 MB/s (2.30 Gbps) | 0.223s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 312.7 MB/s (2.50 Gbps) | 0.206s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.424s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 322.5 MB/s (2.58 Gbps) | 0.199s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 342.7 MB/s (2.74 Gbps) | 0.187s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.330s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 334.9 MB/s (2.68 Gbps) | 0.192s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 339.5 MB/s (2.72 Gbps) | 0.189s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.331s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 335.1 MB/s (2.68 Gbps) | 0.192s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 340.1 MB/s (2.72 Gbps) | 0.189s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.331s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 338.8 MB/s (2.71 Gbps) | 0.190s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 430.3 MB/s (3.44 Gbps) | 0.149s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.052s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 422.2 MB/s (3.38 Gbps) | 0.152s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 419.5 MB/s (3.36 Gbps) | 0.153s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.056s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 421.1 MB/s (3.37 Gbps) | 0.152s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 429.9 MB/s (3.44 Gbps) | 0.149s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.052s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 421.1 MB/s (3.37 Gbps) | 0.152s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 420.8 MB/s (3.37 Gbps) | 0.152s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.054s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 426.5 MB/s (3.41 Gbps) | 0.150s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 414.9 MB/s (3.32 Gbps) | 0.154s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.052s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 423.6 MB/s (3.39 Gbps) | 0.151s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 413.2 MB/s (3.31 Gbps) | 0.155s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.053s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 421.1 MB/s (3.37 Gbps) | 0.152s |  |

