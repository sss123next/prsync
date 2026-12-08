//! Statistics collection and `--stats` output in rsync-compatible format.

use std::time::{Duration, Instant};

/// Transfer statistics matching rsync's `--stats` output.
#[derive(Debug, Clone)]
pub struct RsyncStats {
    // ── File counters ───────────────────────────────────────
    /// Number of files transferred (new or updated).
    pub files_transferred: u64,
    /// Total number of files considered.
    pub total_files: u64,
    /// Number of files that were up-to-date (skipped).
    pub files_up_to_date: u64,

    // ── Byte counters ───────────────────────────────────────
    /// Total size of all source files (bytes).
    pub total_size: u64,
    /// Number of bytes actually transferred over the wire.
    pub transferred_bytes: u64,
    /// Bytes of literal data sent (not matched in destination).
    pub literal_bytes: u64,
    /// Bytes of matched data (not sent, found in destination).
    pub matched_bytes: u64,

    // ── Chunk counters ──────────────────────────────────────
    /// Total chunks across all files.
    pub total_chunks: u64,
    /// Chunks that were missing and needed transfer.
    pub missing_chunks: u64,

    // ─── Timing ─────────────────────────────────────────────
    /// When the sync started.
    pub start_time: Instant,
    /// Duration of file list generation.
    pub file_list_generation_time: Duration,
    /// Duration of file list transfer.
    pub file_list_transfer_time: Duration,
    /// Total sync duration.
    pub total_time: Duration,
}

impl Default for RsyncStats {
    fn default() -> Self {
        Self::new()
    }
}

impl RsyncStats {
    /// Create new stats with start time set to now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            files_transferred: 0,
            total_files: 0,
            files_up_to_date: 0,
            total_size: 0,
            transferred_bytes: 0,
            literal_bytes: 0,
            matched_bytes: 0,
            total_chunks: 0,
            missing_chunks: 0,
            start_time: Instant::now(),
            file_list_generation_time: Duration::ZERO,
            file_list_transfer_time: Duration::ZERO,
            total_time: Duration::ZERO,
        }
    }

    /// Record that a file was transferred.
    pub fn record_file(&mut self, size: u64, transferred: u64) {
        self.files_transferred += 1;
        self.total_size += size;
        self.transferred_bytes += transferred;
    }

    /// Record chunk stats for one file.
    pub fn record_chunks(&mut self, total: u64, missing: u64, file_size: u64, bytes_sent: u64) {
        self.total_chunks += total;
        self.missing_chunks += missing;
        self.literal_bytes += bytes_sent;
        self.matched_bytes += file_size.saturating_sub(bytes_sent);
    }

    /// Finalise timing: set total_time from the internal start_time.
    pub fn finalise(&mut self) {
        self.total_time = self.start_time.elapsed();
    }

    /// Print stats in rsync-compatible format to stderr.
    pub fn print(&self) {
        let total_time = if self.total_time == Duration::ZERO {
            self.start_time.elapsed()
        } else {
            self.total_time
        };

        let mb = |b: u64| -> f64 { b as f64 / 1_048_576.0 };
        let secs = total_time.as_secs_f64();
        let speed = if secs > 0.0 {
            self.transferred_bytes as f64 / secs / 1_048_576.0
        } else {
            0.0
        };

        let sep = "─".repeat(60);
        eprintln!();
        eprintln!("{}", sep);
        eprintln!("  Number of files: {}", self.total_files);
        eprintln!("  Number of files transferred: {}", self.files_transferred);
        eprintln!("  Number of files up-to-date: {}", self.files_up_to_date);
        eprintln!();
        eprintln!("  Total file size: {:.2} MB", mb(self.total_size));
        eprintln!("  Total transferred: {:.2} MB", mb(self.transferred_bytes));
        eprintln!("  Literal data: {:.2} MB", mb(self.literal_bytes));
        eprintln!("  Matched data: {:.2} MB", mb(self.matched_bytes));
        eprintln!();
        eprintln!("  Total chunks: {}", self.total_chunks);
        eprintln!("  Missing chunks: {}", self.missing_chunks);
        eprintln!();
        eprintln!("  Total time: {:.3} sec", secs);
        eprintln!("  Speed: {:.2} MB/sec", speed);
        eprintln!("{}", sep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stats_new() {
        let stats = RsyncStats::new();
        assert_eq!(stats.files_transferred, 0);
        assert_eq!(stats.total_size, 0);
    }

    #[test]
    fn test_record_file() {
        let mut stats = RsyncStats::new();
        stats.record_file(1000, 500);
        assert_eq!(stats.files_transferred, 1);
        assert_eq!(stats.total_size, 1000);
        assert_eq!(stats.transferred_bytes, 500);
    }

    #[test]
    fn test_record_chunks() {
        let mut stats = RsyncStats::new();
        stats.record_chunks(100, 30, 1_000_000, 300_000);
        assert_eq!(stats.total_chunks, 100);
        assert_eq!(stats.missing_chunks, 30);
        assert_eq!(stats.literal_bytes, 300_000);
        assert_eq!(stats.matched_bytes, 700_000);
    }

    #[test]
    fn test_finalise() {
        let mut stats = RsyncStats::new();
        std::thread::sleep(std::time::Duration::from_millis(1));
        stats.finalise();
        assert!(stats.total_time.as_nanos() > 0);
    }

    #[test]
    fn test_print_does_not_panic() {
        let mut stats = RsyncStats::new();
        stats.record_file(1024, 512);
        stats.finalise();
        // Just check it doesn't panic
        stats.print();
    }
}
