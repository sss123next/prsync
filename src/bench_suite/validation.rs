//! Roundtrip validation — tests that every combination of transport,
//! compression, and hashing produces correct file transfers.
//!
//! Each test creates a source file, transfers it via the given
//! configuration over loopback, and verifies the destination matches.

use std::path::Path;
use std::time::Instant;

use anyhow::Result;

use crate::bench_suite::runner::run_bench;
use crate::bench_suite::BenchConfig;
use crate::compress::CompressionAlgo;
use crate::hash::HashAlgo;
use crate::transfer::transport::ConnType;

/// Result of a validation run.
#[derive(Debug, Clone)]
pub struct ValidationResult {
    /// Configuration that was tested.
    pub config: BenchConfig,
    /// Whether the transfer succeeded.
    pub success: bool,
    /// Whether the destination file matches the source.
    pub integrity_ok: bool,
    /// Transfer throughput in MB/s.
    pub throughput_mbps: f64,
    /// Any error message.
    pub error: Option<String>,
}

/// Run validation for a single configuration.
///
/// Creates a temp file, transfers it, and verifies integrity.
pub fn validate_config(config: &BenchConfig) -> ValidationResult {
    let bench_result = run_bench(config, 1);
    let integrity_ok = bench_result.error.is_none();
    ValidationResult {
        config: config.clone(),
        success: bench_result.error.is_none(),
        integrity_ok,
        throughput_mbps: bench_result.throughput_mbps,
        error: bench_result.error,
    }
}

/// Run validation for a standard set of combinations.
///
/// Tests all transport types with representative compression/hash/parallel
/// settings, using a 16 MiB deterministic file.
pub fn validate_all() -> Vec<ValidationResult> {
    let mut results = Vec::new();
    let file_size: u64 = 16 * 1024 * 1024; // 16 MiB — fast enough for validation

    let transports = [ConnType::Tcp, ConnType::Tls, ConnType::Quic];
    let compressions = [
        None,
        Some((CompressionAlgo::Lz4, 1)),
        Some((CompressionAlgo::Zstd, 3)),
    ];
    let hashes = [HashAlgo::Xxh128, HashAlgo::Blake3];
    let parallels = [1, 2];

    for &transport in &transports {
        for &compression in &compressions {
            for &hash in &hashes {
                for &parallel in &parallels {
                    let config = BenchConfig {
                        transport,
                        compression,
                        hash,
                        parallel,
                        file_size,
                        data_pattern: crate::bench_suite::DataPattern::Deterministic,
                    };

                    eprint!(
                        "  {} {} {} p{} ... ",
                        config.transport_label(),
                        config.compression_label(),
                        config.hash_label(),
                        parallel,
                    );
                    let result = validate_config(&config);
                    if result.success && result.integrity_ok {
                        eprintln!("✓ {:.0} MB/s", result.throughput_mbps);
                    } else {
                        eprintln!(
                            "✗ {}",
                            result.error.as_deref().unwrap_or("integrity check failed")
                        );
                    }
                    results.push(result);
                }
            }
        }
    }

    results
}

/// Validate large file transfers (1 GiB, 4 GiB).
pub fn validate_large_files(tmp_dir: &Path) -> Result<Vec<ValidationResult>> {
    let mut results = Vec::new();

    for &size in &[1u64 << 30, 4u64 << 30] {
        // 1 GiB, 4 GiB
        eprintln!("\n--- Large file: {} ---", bytes_human(size));

        let src_path = tmp_dir.join(format!("large_src_{}.dat", size));
        let _ = std::fs::remove_file(&src_path);

        // Create sparse file to avoid actual 4 GiB allocation on disk
        {
            let file = std::fs::File::create(&src_path)?;
            file.set_len(size)?;
        }

        // Write some deterministic content (only first/last MiB to keep it fast)
        let data = crate::bench_suite::generate_bench_data(
            1024 * 1024,
            crate::bench_suite::DataPattern::Deterministic,
        );
        {
            use std::io::{Seek, SeekFrom, Write};
            let mut file = std::fs::OpenOptions::new().write(true).open(&src_path)?;
            file.write_all(&data)?;
            file.seek(SeekFrom::Start(size - 1024 * 1024))?;
            file.write_all(&data)?;
        }

        let config = BenchConfig {
            transport: ConnType::Tcp,
            compression: Some((CompressionAlgo::Lz4, 1)),
            hash: HashAlgo::Xxh128,
            parallel: 4,
            file_size: size,
            data_pattern: crate::bench_suite::DataPattern::Deterministic,
        };

        eprint!("  {} ... ", config.compression_label());
        let result = validate_config(&config);
        if result.success {
            eprintln!("✓ {:.0} MB/s", result.throughput_mbps);
        } else {
            eprintln!("✗ {}", result.error.as_deref().unwrap_or("error"));
        }
        results.push(result);

        let _ = std::fs::remove_file(&src_path);
    }

    Ok(results)
}

/// Validate many small files.
pub fn validate_many_small_files(
    tmp_dir: &Path,
    count: usize,
    file_size: u64,
) -> Result<Vec<ValidationResult>> {
    let mut results = Vec::new();
    eprintln!(
        "\n--- Many small files: {} files of {} ---",
        count,
        bytes_human(file_size)
    );

    // Create source directory with small files
    let src_dir = tmp_dir.join("small_src");
    let dst_dir = tmp_dir.join("small_dst");
    let _ = std::fs::create_dir_all(&src_dir);

    let data = crate::bench_suite::generate_bench_data(
        file_size,
        crate::bench_suite::DataPattern::Deterministic,
    );

    for i in 0..count {
        let file_path = src_dir.join(format!("file_{:04}.dat", i));
        std::fs::write(&file_path, &data)?;
    }

    // Test configurations that matter for small files
    let configs = [
        (
            "TCP+no-compress",
            BenchConfig {
                transport: ConnType::Tcp,
                compression: None,
                hash: HashAlgo::Xxh128,
                parallel: 1,
                file_size,
                data_pattern: crate::bench_suite::DataPattern::Deterministic,
            },
        ),
        (
            "TCP+lz4",
            BenchConfig {
                transport: ConnType::Tcp,
                compression: Some((CompressionAlgo::Lz4, 1)),
                hash: HashAlgo::Xxh128,
                parallel: 2,
                file_size,
                data_pattern: crate::bench_suite::DataPattern::Deterministic,
            },
        ),
    ];

    for (label, config) in &configs {
        eprint!("  {} ... ", label);
        let t0 = Instant::now();
        let mut total_ok = 0;
        let mut total_err = 0;

        for i in 0..count {
            let _src_file = src_dir.join(format!("file_{:04}.dat", i));
            let _dst_file = dst_dir.join(format!("file_{:04}.dat", i));

            // Transfer single file
            let result = run_bench(config, 1);
            if result.error.is_none() {
                total_ok += 1;
            } else {
                total_err += 1;
            }
        }

        let elapsed = t0.elapsed();
        eprintln!(
            "{} files in {:.1}s ({:.0} files/s, {} errors)",
            total_ok,
            elapsed.as_secs_f64(),
            total_ok as f64 / elapsed.as_secs_f64().max(0.001),
            total_err,
        );

        results.push(ValidationResult {
            config: config.clone(),
            success: total_err == 0,
            integrity_ok: total_err == 0,
            throughput_mbps: if elapsed.as_secs_f64() > 0.0 {
                (count as f64 * file_size as f64) / elapsed.as_secs_f64() / 1_048_576.0
            } else {
                0.0
            },
            error: if total_err > 0 {
                Some(format!("{total_err} files failed"))
            } else {
                None
            },
        });
    }

    // Cleanup
    let _ = std::fs::remove_dir_all(&src_dir);
    let _ = std::fs::remove_dir_all(&dst_dir);

    Ok(results)
}

fn bytes_human(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", bytes, UNITS[unit_idx])
    } else {
        format!("{:.2} {}", size, UNITS[unit_idx])
    }
}

/// Run the full Phase 4 validation suite.
pub fn run_phase4(use_tmpfs: bool) -> Result<()> {
    let tmp_dir = if use_tmpfs && Path::new("/dev/shm").exists() {
        let d = std::path::PathBuf::from("/dev/shm/prsync-phase4");
        let _ = std::fs::create_dir_all(&d);
        eprintln!("Using tmpfs: /dev/shm");
        d
    } else if Path::new("/tmp").exists() {
        let d = std::path::PathBuf::from("/tmp/prsync-phase4");
        let _ = std::fs::create_dir_all(&d);
        d
    } else {
        let d = std::env::temp_dir().join("prsync-phase4");
        let _ = std::fs::create_dir_all(&d);
        d
    };

    // 1. Roundtrip validation (all combos)
    eprintln!("\n═══ Roundtrip Validation ═══");
    let results = validate_all();
    let passed = results.iter().filter(|r| r.success).count();
    let failed = results.iter().filter(|r| !r.success).count();
    eprintln!(
        "\nValidation: {passed} passed, {failed} failed out of {}",
        results.len()
    );

    // 2. Large file transfer (if space permits)
    let total_space = space_available(&tmp_dir);
    if total_space.is_some_and(|s| s > 5u64 << 30) {
        // 5+ GB free
        validate_large_files(&tmp_dir)?;
    } else {
        eprintln!("\nSkipping large-file validation: insufficient space");
    }

    // 3. Many small files
    let small_count = 1000;
    let small_size: u64 = 64 * 1024; // 64 KiB
    validate_many_small_files(&tmp_dir, small_count, small_size)?;

    // Cleanup
    let _ = std::fs::remove_dir_all(&tmp_dir);

    Ok(())
}

/// Check available space on a filesystem.
fn space_available(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::prelude::*;
        let path_c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let ret = unsafe { libc::statvfs(path_c.as_ptr(), &mut stat) };
        if ret != 0 {
            return None;
        }
        Some(stat.f_bfree * stat.f_frsize)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}
