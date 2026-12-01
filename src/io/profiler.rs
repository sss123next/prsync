//! Disk I/O profiler — detects storage medium and selects optimal
//! read/write parameters based on the storage type.
//!
//! # Storage profiles
//!
//! | Profile | Rotational | Sequential Read | Write Pattern | Batch Size |
//! |---------|-----------|-----------------|---------------|------------|
//! | HDD     | Yes       | 150+ MB/s       | Large sequential chunks, avoid random I/O | 1-4 MiB |
//! | SSD SATA| No        | ~500 MB/s       | Random I/O ok, write degrades after DRAM cache | 256 KiB - 1 MiB |
//! | NVMe    | No        | 3+ GB/s         | Minimal tuning needed | 64-256 KiB |
//!
//! Detection uses sysfs `/sys/block/<dev>/queue/rotational` and
//! a short sequential read benchmark.

use std::path::Path;
use std::time::Instant;

/// Storage medium type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageType {
    /// Spinning hard disk — avoid random I/O, prefer large sequential blocks.
    Hdd,
    /// SATA SSD — ok with random I/O, but write speed drops after DRAM cache fills.
    SsdSata,
    /// NVMe SSD — high bandwidth, minimal tuning needed.
    Nvme,
    /// Unknown — use conservative defaults.
    Unknown,
}

/// I/O parameters tuned for a specific storage medium.
#[derive(Debug, Clone, Copy)]
pub struct IoProfile {
    /// Storage type this profile targets.
    pub storage: StorageType,
    /// Recommended read batch size (bytes) — how much to read at once
    /// from mmap'd regions.  Larger = fewer read syscalls.
    pub read_batch_size: usize,
    /// Recommended write batch size (bytes) — buffer this much before
    /// issuing a write/pwrite syscall.
    pub write_batch_size: usize,
    /// Whether to coalesce small writes into larger ones.
    /// HDD: yes, SSD: maybe, NVMe: no.
    pub coalesce_writes: bool,
    /// Minimum write size before flushing to disk (bytes).
    /// Larger values reduce write amplification on HDDs.
    pub min_write_size: usize,
    /// Whether to attempt O_DIRECT (bypasses page cache).
    /// Only beneficial for some workloads on HDD and NVMe.
    pub prefer_direct_io: bool,
    /// Prefetch hint — number of pages to read ahead.
    /// Higher values help sequential reads on HDD.
    pub prefetch_pages: usize,
}

impl IoProfile {
    /// Detect storage type for the given path and return the optimal profile.
    ///
    /// Uses:
    /// 1. sysfs `/sys/block/<dev>/queue/rotational` to detect HDD vs SSD
    /// 2. NVMe detection via device name (nvme*)
    /// 3. If detection fails, runs a short sequential read benchmark
    pub fn detect(path: &Path) -> Self {
        let storage = detect_storage_type(path);
        Self::for_storage(storage)
    }

    /// Return the optimal I/O profile for a given storage type.
    pub fn for_storage(storage: StorageType) -> Self {
        match storage {
            StorageType::Hdd => Self {
                storage,
                read_batch_size: 4 * 1024 * 1024,    // 4 MiB — large sequential reads
                write_batch_size: 1 * 1024 * 1024,   // 1 MiB — amortise seek time
                coalesce_writes: true,
                min_write_size: 256 * 1024,           // 256 KiB — avoid small random writes
                prefer_direct_io: false,               // O_DIRECT can hurt on HDD with kernel cache
                prefetch_pages: 128,                   // ~512 KiB read-ahead
            },
            StorageType::SsdSata => Self {
                storage,
                read_batch_size: 1 * 1024 * 1024,    // 1 MiB
                write_batch_size: 512 * 1024,         // 512 KiB — balance latency vs throughput
                coalesce_writes: false,                // SATA SSD handles random writes fine
                min_write_size: 64 * 1024,            // 64 KiB
                prefer_direct_io: false,
                prefetch_pages: 64,                    // ~256 KiB read-ahead
            },
            StorageType::Nvme => Self {
                storage,
                read_batch_size: 256 * 1024,          // 256 KiB — NVMe excels at small I/O depth
                write_batch_size: 128 * 1024,         // 128 KiB
                coalesce_writes: false,
                min_write_size: 64 * 1024,            // 64 KiB
                prefer_direct_io: false,
                prefetch_pages: 32,                    // ~128 KiB read-ahead
            },
            StorageType::Unknown => Self {
                storage,
                read_batch_size: 1 * 1024 * 1024,    // Conservative: 1 MiB
                write_batch_size: 512 * 1024,         // 512 KiB
                coalesce_writes: false,
                min_write_size: 64 * 1024,
                prefer_direct_io: false,
                prefetch_pages: 64,
            },
        }
    }
}

/// Detect the storage type for a file path.
///
/// Resolves the device from the path (via stat), then queries sysfs.
fn detect_storage_type(path: &Path) -> StorageType {
    // Use path's parent or the path itself to find the mount point
    let device = resolve_device(path);
    let device = match device {
        Some(d) => d,
        None => return StorageType::Unknown,
    };

    // Check rotational flag
    let rotational_path = format!("/sys/block/{device}/queue/rotational");
    if let Ok(content) = std::fs::read_to_string(&rotational_path) {
        match content.trim() {
            "1" => {
                // Rotational = HDD (unless it's an SMR drive masquerading)
                return StorageType::Hdd;
            }
            "0" => {
                // Non-rotational = SSD or NVMe
                // Check if it's NVMe
                if device.starts_with("nvme") || device.starts_with("nvm") {
                    return StorageType::Nvme;
                }
                return StorageType::SsdSata;
            }
            _ => {}
        }
    }

    // Fallback: check device name patterns
    if device.starts_with("nvme") || device.starts_with("nvm") {
        return StorageType::Nvme;
    }
    if device.starts_with("sd") || device.starts_with("hd") {
        // Could be HDD or SSD — try a short benchmark
        return benchmark_storage(path).unwrap_or(StorageType::Unknown);
    }

    StorageType::Unknown
}

/// Resolve the block device name for a file path.
fn resolve_device(path: &Path) -> Option<String> {
    // Try stat to get the device ID, then find matching block device
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::fs::MetadataExt;
        let dev = meta.st_dev();
        // Read /proc/self/mountinfo to find the device
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
        for line in mounts.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 10 {
                // Format: id parent major:minor root mount_point options...
                let dev_id = parts.get(2)?;
                let mount_point = parts.get(4)?;
                if *mount_point == "/" {
                    // Check if this mount has our device
                    let major_minor: Vec<&str> = dev_id.split(':').collect();
                    if major_minor.len() == 2 {
                        let major: u64 = major_minor[0].parse().ok()?;
                        let minor: u64 = major_minor[1].parse().ok()?;
                        let fs_dev = (major << 20) | minor; // Linux kdev_t encoding
                        if fs_dev == dev {
                            // Found matching device — get its name
                            // Read /proc/self/diskstats for device name
                            let stats = std::fs::read_to_string("/proc/diskstats").ok()?;
                            for line in stats.lines() {
                                let fields: Vec<&str> = line.split_whitespace().collect();
                                if fields.len() >= 14 {
                                    let dmajor: u64 = fields[0].parse().ok()?;
                                    let dminor: u64 = fields[1].parse().ok()?;
                                    if dmajor == major && dminor == minor {
                                        let name = fields[2];
                                        // Skip partitions — look for the parent device
                                        if !name.chars().any(|c| c.is_ascii_digit()) || name.ends_with('p') {
                                            return Some(name.to_string());
                                        }
                                        // It might be a partition; try to find parent
                                        let parent = trim_partition_number(name);
                                        return Some(parent.to_string());
                                    }
                                }
                            }
                            return None;
                        }
                    }
                }
            }
        }
    }
    // Fallback: parse device from /proc/mounts for the path
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    for line in mounts.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && path.starts_with(parts[1]) {
            let device_path = parts[0];
            // Extract device name from /dev/sda or /dev/nvme0n1
            if let Some(name) = device_path.strip_prefix("/dev/") {
                return Some(trim_partition_number(name).to_string());
            }
        }
    }
    None
}

/// Remove partition number from a device name.
/// e.g. "sda1" → "sda", "nvme0n1p2" → "nvme0n1"
fn trim_partition_number(name: &str) -> &str {
    if name.starts_with("nvme") {
        // nvme0n1p2 → nvme0n1 (trim everything after last 'p')
        if let Some(p) = name.rfind(|c: char| c == 'p' && name[..].contains("n")) {
            // Only trim if there's a digit after the 'p'
            let after = &name[p+1..];
            if after.chars().all(|c| c.is_ascii_digit()) {
                return &name[..p];
            }
        }
        name
    } else {
        // sda1 → sda
        name.trim_end_matches(|c: char| c.is_ascii_digit())
    }
}

/// Run a short benchmark to determine if storage is HDD or SSD.
///
/// Writes and reads a 16 MiB file sequentially, measuring throughput.
/// HDD thresholds: < 300 MB/s sequential write = likely HDD.
fn benchmark_storage(path: &Path) -> Option<StorageType> {
    let bench_dir = path.parent().unwrap_or(Path::new("."));
    let bench_file = bench_dir.join(".prsync-io-probe");
    let size: usize = 16 * 1024 * 1024; // 16 MiB

    // Generate sequential data
    let data = vec![0xABu8; size];

    // Sequential write benchmark
    let write_start = Instant::now();
    std::fs::write(&bench_file, &data).ok()?;
    let write_elapsed = write_start.elapsed();

    // Sequential read benchmark
    let read_start = Instant::now();
    let _read_data = std::fs::read(&bench_file).ok()?;
    let read_elapsed = read_start.elapsed();

    // Cleanup
    let _ = std::fs::remove_file(&bench_file);

    let write_mbps = if write_elapsed.as_secs_f64() > 0.0 {
        size as f64 / write_elapsed.as_secs_f64() / 1_048_576.0
    } else {
        0.0
    };

    let read_mbps = if read_elapsed.as_secs_f64() > 0.0 {
        size as f64 / read_elapsed.as_secs_f64() / 1_048_576.0
    } else {
        0.0
    };

    eprintln!(
        "prsync: I/O probe — {:.0} MB/s write, {:.0} MB/s read on {}",
        write_mbps, read_mbps,
        bench_dir.display(),
    );

    // Heuristic: < 200 MB/s sustained write → likely HDD
    // > 800 MB/s read → likely NVMe
    if write_mbps < 200.0 {
        Some(StorageType::Hdd)
    } else if read_mbps > 800.0 {
        Some(StorageType::Nvme)
    } else {
        Some(StorageType::SsdSata)
    }
}

/// Get a human-readable label for a storage type.
pub fn storage_label(storage: StorageType) -> &'static str {
    match storage {
        StorageType::Hdd => "SATA HDD",
        StorageType::SsdSata => "SATA SSD",
        StorageType::Nvme => "NVMe",
        StorageType::Unknown => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hdd_profile() {
        let profile = IoProfile::for_storage(StorageType::Hdd);
        assert_eq!(profile.read_batch_size, 4 * 1024 * 1024);
        assert!(profile.coalesce_writes);
        assert!(profile.min_write_size >= 128 * 1024);
    }

    #[test]
    fn test_nvme_profile() {
        let profile = IoProfile::for_storage(StorageType::Nvme);
        assert_eq!(profile.read_batch_size, 256 * 1024);
        assert!(!profile.coalesce_writes);
    }

    #[test]
    fn test_trim_partition() {
        assert_eq!(trim_partition_number("sda1"), "sda");
        assert_eq!(trim_partition_number("sda"), "sda");
        assert_eq!(trim_partition_number("nvme0n1p2"), "nvme0n1");
        assert_eq!(trim_partition_number("nvme0n1"), "nvme0n1");
    }

    #[test]
    fn test_resolve_device_current_dir() {
        // At minimum, should not crash
        let path = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
        let dev = resolve_device(&path);
        // May be None in sandbox, but shouldn't panic
        if let Some(d) = dev {
            assert!(!d.is_empty());
        }
    }
}
