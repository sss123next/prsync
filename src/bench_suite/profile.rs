//! Predefined benchmark profiles for common use cases.
//!
//! Each profile defines a set of configurations that reflect real-world
//! scenarios — fast LAN, balanced internet, secure transfer, etc.

use crate::bench_suite::BenchConfig;
use crate::bench_suite::DataPattern;
use crate::compress::CompressionAlgo;
use crate::hash::HashAlgo;
use crate::transfer::transport::ConnType;

/// A named profile with a set of benchmark configurations.
#[derive(Clone)]
pub struct BenchProfile {
    /// Profile name (e.g. "fast-lan", "secure-wan").
    pub name: &'static str,
    /// Short description.
    pub description: &'static str,
    /// Configurations to run for this profile.
    pub configs: Vec<BenchConfig>,
}

/// Build all standard profiles.
pub fn all_profiles() -> Vec<BenchProfile> {
    vec![
        fast_lan(),
        balanced(),
        secure(),
        lossy(),
        max_compress(),
        local_nvme(),
        tls_quic_multi(),
        p8_debug(),
    ]
}

/// Fast LAN profile: TCP, no compression, xxh128, high parallelism.
fn fast_lan() -> BenchProfile {
    let file_size = 512 * 1024 * 1024; // 512 MiB
    let mut configs = Vec::new();

    for parallel in [1, 2, 4, 8] {
        configs.push(BenchConfig {
            transport: ConnType::Tcp,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "fast-lan",
        description: "TCP + no compression + xxh128 — max throughput on low-latency LAN",
        configs,
    }
}

/// Balanced profile: TCP + lz4 + xxh128, moderate parallelism.
fn balanced() -> BenchProfile {
    let file_size = 512 * 1024 * 1024;
    let mut configs = Vec::new();

    for parallel in [1, 2, 4] {
        configs.push(BenchConfig {
            transport: ConnType::Tcp,
            compression: Some((CompressionAlgo::Lz4, 1)),
            hash: HashAlgo::Xxh128,
            parallel,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "balanced",
        description: "TCP + lz4/l1 + xxh128 — good balance of speed and bandwidth savings",
        configs,
    }
}

/// Secure profile: TLS + zstd + blake3.
fn secure() -> BenchProfile {
    let file_size = 256 * 1024 * 1024;
    let mut configs = Vec::new();

    for compression in &[None, Some((CompressionAlgo::Zstd, 3))] {
        configs.push(BenchConfig {
            transport: ConnType::Tls,
            compression: *compression,
            hash: HashAlgo::Blake3,
            parallel: 1,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "secure",
        description: "TLS + blake3 — encrypted, integrity-verified transfer",
        configs,
    }
}

/// Lossy link profile: QUIC + lz4 + xxh128.
fn lossy() -> BenchProfile {
    let file_size = 128 * 1024 * 1024;
    let mut configs = Vec::new();

    for compression in &[None, Some((CompressionAlgo::Lz4, 1))] {
        configs.push(BenchConfig {
            transport: ConnType::Quic,
            compression: *compression,
            hash: HashAlgo::Xxh128,
            parallel: 1,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "lossy",
        description: "QUIC + lz4 — loss-tolerant, multiplexed transfer",
        configs,
    }
}

/// Max compression: TLS + zstd high level + blake3 — minimal bandwidth.
fn max_compress() -> BenchProfile {
    BenchProfile {
        name: "max-compress",
        description: "TLS + zstd/l9 + blake3 — maximum compression, minimal bandwidth usage",
        configs: vec![
            BenchConfig {
                transport: ConnType::Tls,
                compression: Some((CompressionAlgo::Zstd, 9)),
                hash: HashAlgo::Blake3,
                parallel: 1,
                file_size: 256 * 1024 * 1024,
                data_pattern: DataPattern::Deterministic,
            },
            BenchConfig {
                transport: ConnType::Tls,
                compression: Some((CompressionAlgo::Zstd, 9)),
                hash: HashAlgo::Blake3,
                parallel: 1,
                file_size: 256 * 1024 * 1024,
                data_pattern: DataPattern::Zeroes,
            },
            BenchConfig {
                transport: ConnType::Tls,
                compression: Some((CompressionAlgo::Zstd, 9)),
                hash: HashAlgo::Blake3,
                parallel: 1,
                file_size: 256 * 1024 * 1024,
                data_pattern: DataPattern::Random,
            },
        ],
    }
}

/// Local NVMe profile: max parallelism, no compression, xxh128.
fn local_nvme() -> BenchProfile {
    let mut configs = Vec::new();

    for parallel in [4, 8, 16] {
        configs.push(BenchConfig {
            transport: ConnType::Tcp,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel,
            file_size: 1024 * 1024 * 1024, // 1 GiB
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "local-nvme",
        description: "TCP + no compression + xxh128 — maximum local throughput (NVMe→NVMe)",
        configs,
    }
}

/// TLS & QUIC multi-connection profile: measures crypto scaling.
fn tls_quic_multi() -> BenchProfile {
    let file_size = 64 * 1024 * 1024; // 64 MiB
    let mut configs = Vec::new();

    // TLS: no compression, xxh128, scaling p=1,2,4
    for &parallel in &[1, 2, 4] {
        configs.push(BenchConfig {
            transport: ConnType::Tls,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    // QUIC: no compression, xxh128, scaling p=1,2,4
    for &parallel in &[1, 2, 4] {
        configs.push(BenchConfig {
            transport: ConnType::Quic,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }

    BenchProfile {
        name: "tls-quic-multi",
        description: "TLS & QUIC no-compression, p=1..4 — measures crypto parallelism scaling",
        configs,
    }
}

/// Isolated p=8 tests for failure debugging.
fn p8_debug() -> BenchProfile {
    let file_size = 64 * 1024 * 1024;
    let mut configs = Vec::new();
    // TLS progressive p — find exact failure threshold
    // TLS p=6,7,8
    for &p in &[6, 7, 8] {
        configs.push(BenchConfig {
            transport: ConnType::Tls,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel: p,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }
    // QUIC p=6,7,8
    for &p in &[6, 7, 8] {
        configs.push(BenchConfig {
            transport: ConnType::Quic,
            compression: None,
            hash: HashAlgo::Xxh128,
            parallel: p,
            file_size,
            data_pattern: DataPattern::Deterministic,
        });
    }
    BenchProfile {
        name: "p8-debug",
        description: "TLS & QUIC p=6,7,8 — multi-connection stress test",
        configs,
    }
}

/// Build a comprehensive matrix of all combinations (smaller file size
/// to keep runtime manageable).
pub fn comprehensive_matrix() -> Vec<BenchConfig> {
    let file_size = 64 * 1024 * 1024; // 64 MiB per test
    let mut configs = Vec::new();

    let transports = [ConnType::Tcp, ConnType::Tls, ConnType::Quic];
    let compressions = [
        None,
        Some((CompressionAlgo::Lz4, 1)),
        Some((CompressionAlgo::Zstd, 3)),
    ];
    let hashes = [HashAlgo::Xxh128, HashAlgo::Blake3];
    let parallels = [1, 2, 4];
    let patterns = [
        DataPattern::Deterministic,
        DataPattern::Zeroes,
        DataPattern::Random,
    ];

    for &transport in &transports {
        for &compression in &compressions {
            for &hash in &hashes {
                for &parallel in &parallels {
                    for &pattern in &patterns {
                        configs.push(BenchConfig {
                            transport,
                            compression,
                            hash,
                            parallel,
                            file_size,
                            data_pattern: pattern,
                        });
                    }
                }
            }
        }
    }

    configs
}
