

# Benchmark Report — 2026-12-01 04:59:01
**Commit:** `74f4f0d`
**System:** sss-desktop — 7.3.5 x86_64 — AMD Ryzen 9 5950X 16-Core Processor (6 CPUs)

## QUIC Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 86.7 MB/s (0.69 Gbps) | 0.738s |  |
| none | xxh128 | 1 | 64.00 MiB | 84.0 MB/s (0.67 Gbps) | 0.762s |  |
| none | xxh128 | 1 | 64.00 MiB | 70.2 MB/s (0.56 Gbps) | 0.912s |  |
| none | xxh128 | 2 | 64.00 MiB | 88.3 MB/s (0.71 Gbps) | 0.725s |  |
| none | xxh128 | 2 | 64.00 MiB | 71.7 MB/s (0.57 Gbps) | 0.892s |  |
| none | xxh128 | 2 | 64.00 MiB | 80.3 MB/s (0.64 Gbps) | 0.797s |  |
| none | xxh128 | 4 | 64.00 MiB | 75.9 MB/s (0.61 Gbps) | 0.843s |  |
| none | xxh128 | 4 | 64.00 MiB | 87.8 MB/s (0.70 Gbps) | 0.729s |  |
| none | xxh128 | 4 | 64.00 MiB | 91.5 MB/s (0.73 Gbps) | 0.699s |  |
| none | blake3 | 1 | 64.00 MiB | 80.3 MB/s (0.64 Gbps) | 0.797s |  |
| none | blake3 | 1 | 64.00 MiB | 93.5 MB/s (0.75 Gbps) | 0.684s |  |
| none | blake3 | 1 | 64.00 MiB | 93.4 MB/s (0.75 Gbps) | 0.685s |  |
| none | blake3 | 2 | 64.00 MiB | 93.3 MB/s (0.75 Gbps) | 0.686s |  |
| none | blake3 | 2 | 64.00 MiB | 91.3 MB/s (0.73 Gbps) | 0.701s |  |
| none | blake3 | 2 | 64.00 MiB | 93.7 MB/s (0.75 Gbps) | 0.683s |  |
| none | blake3 | 4 | 64.00 MiB | 66.2 MB/s (0.53 Gbps) | 0.967s |  |
| none | blake3 | 4 | 64.00 MiB | 71.9 MB/s (0.58 Gbps) | 0.890s |  |
| none | blake3 | 4 | 64.00 MiB | 78.7 MB/s (0.63 Gbps) | 0.814s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 70.0 MB/s (0.56 Gbps) | 0.918s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.389s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 83.1 MB/s (0.66 Gbps) | 0.773s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 76.8 MB/s (0.61 Gbps) | 0.837s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.323s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 84.2 MB/s (0.67 Gbps) | 0.763s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 85.2 MB/s (0.68 Gbps) | 0.754s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.349s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 81.9 MB/s (0.65 Gbps) | 0.785s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 87.0 MB/s (0.70 Gbps) | 0.739s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.374s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 82.8 MB/s (0.66 Gbps) | 0.776s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 80.4 MB/s (0.64 Gbps) | 0.799s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.341s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 85.4 MB/s (0.68 Gbps) | 0.752s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 79.3 MB/s (0.63 Gbps) | 0.811s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.344s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 73.5 MB/s (0.59 Gbps) | 0.874s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 90.0 MB/s (0.72 Gbps) | 0.711s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.097s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 78.0 MB/s (0.62 Gbps) | 0.820s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 80.3 MB/s (0.64 Gbps) | 0.797s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.098s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 84.4 MB/s (0.68 Gbps) | 0.758s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 85.2 MB/s (0.68 Gbps) | 0.751s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.113s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 72.6 MB/s (0.58 Gbps) | 0.882s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 83.3 MB/s (0.67 Gbps) | 0.769s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.100s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 91.9 MB/s (0.74 Gbps) | 0.697s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 94.6 MB/s (0.76 Gbps) | 0.676s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.084s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 94.3 MB/s (0.75 Gbps) | 0.679s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 92.6 MB/s (0.74 Gbps) | 0.691s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.1 MB/s (0.00 Gbps) | 0.083s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 90.5 MB/s (0.72 Gbps) | 0.708s |  |

## TCP Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 307.3 MB/s (2.46 Gbps) | 0.208s |  |
| none | xxh128 | 1 | 64.00 MiB | 3775.0 MB/s (30.20 Gbps) | 0.017s |  |
| none | xxh128 | 1 | 64.00 MiB | 281.2 MB/s (2.25 Gbps) | 0.228s |  |
| none | xxh128 | 2 | 64.00 MiB | 303.0 MB/s (2.42 Gbps) | 0.211s |  |
| none | xxh128 | 2 | 64.00 MiB | 3944.1 MB/s (31.55 Gbps) | 0.016s |  |
| none | xxh128 | 2 | 64.00 MiB | 279.7 MB/s (2.24 Gbps) | 0.229s |  |
| none | xxh128 | 4 | 64.00 MiB | 311.4 MB/s (2.49 Gbps) | 0.206s |  |
| none | xxh128 | 4 | 64.00 MiB | 3808.7 MB/s (30.47 Gbps) | 0.017s |  |
| none | xxh128 | 4 | 64.00 MiB | 240.1 MB/s (1.92 Gbps) | 0.267s |  |
| none | blake3 | 1 | 64.00 MiB | 212.5 MB/s (1.70 Gbps) | 0.301s |  |
| none | blake3 | 1 | 64.00 MiB | 4003.1 MB/s (32.03 Gbps) | 0.016s |  |
| none | blake3 | 1 | 64.00 MiB | 248.0 MB/s (1.98 Gbps) | 0.258s |  |
| none | blake3 | 2 | 64.00 MiB | 205.5 MB/s (1.64 Gbps) | 0.311s |  |
| none | blake3 | 2 | 64.00 MiB | 3241.3 MB/s (25.93 Gbps) | 0.020s |  |
| none | blake3 | 2 | 64.00 MiB | 259.5 MB/s (2.08 Gbps) | 0.247s |  |
| none | blake3 | 4 | 64.00 MiB | 203.8 MB/s (1.63 Gbps) | 0.314s |  |
| none | blake3 | 4 | 64.00 MiB | 3536.8 MB/s (28.29 Gbps) | 0.018s |  |
| none | blake3 | 4 | 64.00 MiB | 254.9 MB/s (2.04 Gbps) | 0.251s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 225.5 MB/s (1.80 Gbps) | 0.285s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.381s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 188.6 MB/s (1.51 Gbps) | 0.341s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 302.2 MB/s (2.42 Gbps) | 0.213s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.332s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 189.9 MB/s (1.52 Gbps) | 0.338s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 262.6 MB/s (2.10 Gbps) | 0.245s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.341s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 188.6 MB/s (1.51 Gbps) | 0.341s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 195.4 MB/s (1.56 Gbps) | 0.329s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.329s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 271.2 MB/s (2.17 Gbps) | 0.237s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 208.6 MB/s (1.67 Gbps) | 0.308s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.319s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 269.4 MB/s (2.16 Gbps) | 0.239s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 303.7 MB/s (2.43 Gbps) | 0.212s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.317s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 277.2 MB/s (2.22 Gbps) | 0.232s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 296.7 MB/s (2.37 Gbps) | 0.216s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.048s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 269.3 MB/s (2.15 Gbps) | 0.238s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 294.5 MB/s (2.36 Gbps) | 0.217s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.048s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 271.5 MB/s (2.17 Gbps) | 0.236s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 293.6 MB/s (2.35 Gbps) | 0.218s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.071s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 189.3 MB/s (1.51 Gbps) | 0.338s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 212.2 MB/s (1.70 Gbps) | 0.302s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.052s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 200.8 MB/s (1.61 Gbps) | 0.319s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 219.7 MB/s (1.76 Gbps) | 0.291s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.057s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 213.6 MB/s (1.71 Gbps) | 0.300s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 289.1 MB/s (2.31 Gbps) | 0.221s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.048s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 214.9 MB/s (1.72 Gbps) | 0.298s |  |

## TLS Benchmarks

| Compression | Hash | Parallel | File Size | Throughput | Time | Error |
|------------|------|----------|-----------|------------|------|-------|
| none | xxh128 | 1 | 64.00 MiB | 195.0 MB/s (1.56 Gbps) | 0.328s |  |
| none | xxh128 | 1 | 64.00 MiB | 1281.3 MB/s (10.25 Gbps) | 0.050s |  |
| none | xxh128 | 1 | 64.00 MiB | 237.3 MB/s (1.90 Gbps) | 0.270s |  |
| none | xxh128 | 2 | 64.00 MiB | 191.8 MB/s (1.53 Gbps) | 0.334s |  |
| none | xxh128 | 2 | 64.00 MiB | 1137.7 MB/s (9.10 Gbps) | 0.056s |  |
| none | xxh128 | 2 | 64.00 MiB | 205.5 MB/s (1.64 Gbps) | 0.311s |  |
| none | xxh128 | 4 | 64.00 MiB | 219.9 MB/s (1.76 Gbps) | 0.291s |  |
| none | xxh128 | 4 | 64.00 MiB | 1349.7 MB/s (10.80 Gbps) | 0.047s |  |
| none | xxh128 | 4 | 64.00 MiB | 236.9 MB/s (1.89 Gbps) | 0.270s |  |
| none | blake3 | 1 | 64.00 MiB | 256.7 MB/s (2.05 Gbps) | 0.249s |  |
| none | blake3 | 1 | 64.00 MiB | 1308.7 MB/s (10.47 Gbps) | 0.049s |  |
| none | blake3 | 1 | 64.00 MiB | 203.7 MB/s (1.63 Gbps) | 0.314s |  |
| none | blake3 | 2 | 64.00 MiB | 251.6 MB/s (2.01 Gbps) | 0.254s |  |
| none | blake3 | 2 | 64.00 MiB | 1364.3 MB/s (10.91 Gbps) | 0.047s |  |
| none | blake3 | 2 | 64.00 MiB | 224.2 MB/s (1.79 Gbps) | 0.285s |  |
| none | blake3 | 4 | 64.00 MiB | 267.3 MB/s (2.14 Gbps) | 0.239s |  |
| none | blake3 | 4 | 64.00 MiB | 1422.9 MB/s (11.38 Gbps) | 0.045s |  |
| none | blake3 | 4 | 64.00 MiB | 242.6 MB/s (1.94 Gbps) | 0.264s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 266.0 MB/s (2.13 Gbps) | 0.242s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.341s |  |
| lz4/1 | xxh128 | 1 | 64.00 MiB | 242.5 MB/s (1.94 Gbps) | 0.265s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 246.2 MB/s (1.97 Gbps) | 0.261s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 0.6 MB/s (0.00 Gbps) | 0.442s |  |
| lz4/1 | xxh128 | 2 | 64.00 MiB | 198.9 MB/s (1.59 Gbps) | 0.323s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 217.6 MB/s (1.74 Gbps) | 0.295s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.363s |  |
| lz4/1 | xxh128 | 4 | 64.00 MiB | 214.5 MB/s (1.72 Gbps) | 0.300s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 221.2 MB/s (1.77 Gbps) | 0.290s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.380s |  |
| lz4/1 | blake3 | 1 | 64.00 MiB | 235.4 MB/s (1.88 Gbps) | 0.273s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 259.2 MB/s (2.07 Gbps) | 0.248s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 0.8 MB/s (0.01 Gbps) | 0.342s |  |
| lz4/1 | blake3 | 2 | 64.00 MiB | 244.9 MB/s (1.96 Gbps) | 0.262s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 267.7 MB/s (2.14 Gbps) | 0.240s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 0.7 MB/s (0.01 Gbps) | 0.345s |  |
| lz4/1 | blake3 | 4 | 64.00 MiB | 242.3 MB/s (1.94 Gbps) | 0.265s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 250.2 MB/s (2.00 Gbps) | 0.256s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.056s |  |
| zstd/3 | xxh128 | 1 | 64.00 MiB | 194.9 MB/s (1.56 Gbps) | 0.328s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 198.9 MB/s (1.59 Gbps) | 0.322s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.056s |  |
| zstd/3 | xxh128 | 2 | 64.00 MiB | 228.7 MB/s (1.83 Gbps) | 0.280s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 252.2 MB/s (2.02 Gbps) | 0.254s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.068s |  |
| zstd/3 | xxh128 | 4 | 64.00 MiB | 210.8 MB/s (1.69 Gbps) | 0.304s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 240.4 MB/s (1.92 Gbps) | 0.266s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.057s |  |
| zstd/3 | blake3 | 1 | 64.00 MiB | 177.9 MB/s (1.42 Gbps) | 0.360s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 184.8 MB/s (1.48 Gbps) | 0.346s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.071s |  |
| zstd/3 | blake3 | 2 | 64.00 MiB | 231.3 MB/s (1.85 Gbps) | 0.277s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 214.1 MB/s (1.71 Gbps) | 0.299s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 0.2 MB/s (0.00 Gbps) | 0.056s |  |
| zstd/3 | blake3 | 4 | 64.00 MiB | 168.2 MB/s (1.35 Gbps) | 0.381s |  |

