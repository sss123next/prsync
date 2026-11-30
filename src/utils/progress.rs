//! Progress display — rsync-compatible progress output.
//!
//! Output format (matches rsync -P):
//!
//! ```text
//!   1,234,567  50%   75.23MB/s    0:02:34
//! ```
//!
//! Uses a background thread that periodically reads the current
//! progress from an atomic counter and prints to stderr.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Update interval for the progress display.
const PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// Progress display for a single file transfer.
///
/// Thread-safe: `update()` can be called from any thread.
pub struct ProgressDisplay {
    /// Total bytes to transfer.
    total: u64,
    /// Bytes transferred so far.
    transferred: Arc<AtomicU64>,
    /// When the transfer started.
    start: Instant,
    /// Whether the display is active.
    active: bool,
}

impl ProgressDisplay {
    /// Create a new progress display for a file of `total` bytes.
    #[must_use]
    pub fn new(total: u64) -> Self {
        Self {
            total,
            transferred: Arc::new(AtomicU64::new(0)),
            start: Instant::now(),
            active: true,
        }
    }

    /// Record that `delta` bytes were transferred.
    pub fn update(&self, delta: u64) {
        self.transferred.fetch_add(delta, Ordering::Relaxed);
    }

    /// Get the number of bytes transferred so far.
    #[must_use]
    pub fn bytes_transferred(&self) -> u64 {
        self.transferred.load(Ordering::Relaxed)
    }

    /// Get the total file size.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.total
    }

    /// Get elapsed time since creation.
    #[must_use]
    pub fn elapsed(&self) -> std::time::Duration {
        self.start.elapsed()
    }

    /// Print current progress to stderr.
    pub fn print(&self) {
        let transferred = self.bytes_transferred();
        let elapsed = self.elapsed();
        let secs = elapsed.as_secs_f64();

        let pct = if self.total > 0 {
            (transferred as f64 / self.total as f64 * 100.0).min(100.0)
        } else {
            0.0
        };

        let speed = if secs > 0.0 {
            transferred as f64 / secs
        } else {
            0.0
        };

        let speed_str = if speed >= 1_000_000_000.0 {
            format!("{:.2} GB/s", speed / 1_000_000_000.0)
        } else if speed >= 1_000_000.0 {
            format!("{:.2} MB/s", speed / 1_000_000.0)
        } else if speed >= 1_000.0 {
            format!("{:.2} KB/s", speed / 1_000.0)
        } else {
            format!("{:.0} B/s", speed)
        };

        let total_secs = elapsed.as_secs();
        let hours = total_secs / 3600;
        let mins = (total_secs % 3600) / 60;
        let secs = total_secs % 60;

        let time_str = if hours > 0 {
            format!("{hours}:{mins:02}:{secs:02}")
        } else {
            format!("{mins}:{secs:02}")
        };

        // Format bytes with commas (rsync style)
        let bytes_str = format_number(transferred);

        eprint!("\r    {:>12}  {:>3.0}%   {:>10}    {}", bytes_str, pct, speed_str, time_str);

        if transferred >= self.total {
            eprintln!();
        }
    }

    /// Disable the display (e.g. after transfer completes).
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// Check whether the display is active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Get a reference to the transferred counter for sharing across threads.
    #[must_use]
    pub fn transferred_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.transferred)
    }
}

impl Drop for ProgressDisplay {
    fn drop(&mut self) {
        if self.active && self.bytes_transferred() > 0 {
            self.print();
        }
    }
}

/// Start a background thread that periodically prints progress.
///
/// The thread reads the `transferred` counter every 200ms and prints
/// to stderr. Returns a handle that can be used to stop the thread.
///
/// # Arguments
///
/// * `display` — the progress display to monitor
/// * `file_name` — name of the file being transferred (for display)
///
/// # Returns
///
/// A `ProgressHandle` that will stop the thread when dropped.
pub fn start_progress_thread(
    display: Arc<ProgressDisplay>,
    file_name: String,
) -> ProgressHandle {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

    let handle = std::thread::spawn(move || {
        // Initial print
        eprint!("{}", file_name);
        display.print();

        loop {
            // Check for stop signal with timeout
            if stop_rx.recv_timeout(PROGRESS_INTERVAL).is_ok() {
                break;
            }

            if display.is_active() {
                display.print();
            }
        }

        // Final print
        display.print();
    });

    ProgressHandle {
        thread: Some(handle),
        _stop: stop_tx,
    }
}

/// Handle for a background progress thread.
/// Dropping the handle signals the thread to stop.
pub struct ProgressHandle {
    thread: Option<std::thread::JoinHandle<()>>,
    _stop: std::sync::mpsc::Sender<()>,
}

impl Drop for ProgressHandle {
    fn drop(&mut self) {
        // Signal the thread to stop
        self._stop.send(()).ok();
        // Wait for the thread to finish (with timeout)
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Format a number with commas (e.g. 1234567 → "1,234,567").
fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_number() {
        assert_eq!(format_number(0), "0");
        assert_eq!(format_number(1), "1");
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1000), "1,000");
        assert_eq!(format_number(1234567), "1,234,567");
        assert_eq!(format_number(1000000000), "1,000,000,000");
    }

    #[test]
    fn test_progress_display_new() {
        let pd = ProgressDisplay::new(1000);
        assert_eq!(pd.total_bytes(), 1000);
        assert_eq!(pd.bytes_transferred(), 0);
        assert!(pd.is_active());
    }

    #[test]
    fn test_progress_display_update() {
        let pd = ProgressDisplay::new(1000);
        pd.update(500);
        assert_eq!(pd.bytes_transferred(), 500);
    }

    #[test]
    fn test_progress_print_does_not_panic() {
        let pd = ProgressDisplay::new(1024 * 1024);
        pd.update(512 * 1024);
        pd.print();
    }

    #[test]
    fn test_progress_deactivate() {
        let mut pd = ProgressDisplay::new(1000);
        assert!(pd.is_active());
        pd.deactivate();
        assert!(!pd.is_active());
    }

    #[test]
    fn test_transferred_counter_sharing() {
        let pd = ProgressDisplay::new(1000);
        let counter = pd.transferred_counter();
        counter.fetch_add(200, Ordering::Relaxed);
        assert_eq!(pd.bytes_transferred(), 200);
    }
}
