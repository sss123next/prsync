//! Progress display — rsync-compatible progress output.
//!
//! Output format (matches rsync `-P`):
//!
//! ```text
//! file.bin   1,234,567  50%  123.45MB/s    0:00:34 (xfr#3, to-chk=5/10)
//! ```
//!
//! Uses a background thread that reads an atomic counter every 200 ms
//! and prints to stderr.  The overhead per transferred chunk is one
//! `AtomicU64::fetch_add` — negligible even at millions of chunks/s.
//!
//! # Usage
//!
//! ```ignore
//! if let Some(prog) = FileProgress::start(args.progress, "file.bin", 1024, 3, 10) {
//!     // ... transfer loop ...
//!     prog.update(chunk_len);
//!     // drop(prog) → final line printed, thread joined
//! }
//! ```

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// How often the background thread prints progress (milliseconds).
const TICK_MS: u64 = 200;

// ── Internal state shared between worker and display thread ──────

struct Inner {
    total: u64,
    transferred: AtomicU64,
    start: Instant,
    file_name: String,
    file_index: usize,
    total_files: usize,
    active: AtomicBool,
    human_readable: bool,
}

// ── Public API ─────────────────────────────────────────────────

/// Handle to update progress from the worker thread.
///
/// Dropping this handle signals the background thread to stop,
/// **waits for it to join**, and prints the final progress line.
#[must_use = "dropping the handle stops the progress display"]
pub struct FileProgress {
    inner: Arc<Inner>,
    thread: Option<std::thread::JoinHandle<()>>,
    stop: std::sync::mpsc::Sender<()>,
}

impl FileProgress {
    /// Start progress tracking for one file.
    ///
    /// Returns `None` when `enabled` is `false` — callers can
    /// unconditionally wrap their transfer loop without a separate
    /// `if` guard:
    ///
    /// ```ignore
    /// let prog = FileProgress::start(args.progress, "file", total);
    /// // ...
    /// if let Some(ref p) = prog { p.update(chunk_len); }
    /// ```
    pub fn start(
        enabled: bool,
        file_name: &str,
        total: u64,
        file_index: usize,
        total_files: usize,
        human_readable: bool,
    ) -> Option<Self> {
        if !enabled {
            return None;
        }
        Some(Self::new(
            file_name,
            total,
            file_index,
            total_files,
            human_readable,
        ))
    }

    fn new(
        file_name: &str,
        total: u64,
        file_index: usize,
        total_files: usize,
        human_readable: bool,
    ) -> Self {
        let inner = Arc::new(Inner {
            total,
            transferred: AtomicU64::new(0),
            start: Instant::now(),
            file_name: file_name.to_string(),
            file_index,
            total_files,
            active: AtomicBool::new(true),
            human_readable,
        });

        let (stop, receiver) = std::sync::mpsc::channel::<()>();
        let thread_inner = Arc::clone(&inner);

        let thread = std::thread::Builder::new()
            .name("prsync-progress".into())
            .spawn(move || {
                // Print initial line, then tick every TICK_MS
                Self::print_line(&thread_inner);
                loop {
                    if receiver
                        .recv_timeout(std::time::Duration::from_millis(TICK_MS))
                        .is_ok()
                    {
                        // Stop signal received → print final summary and exit
                        Self::print_line(&thread_inner);
                        eprintln!(); // newline after the \r line
                        return;
                    }
                    if thread_inner.active.load(Ordering::Acquire) {
                        Self::print_line(&thread_inner);
                    }
                }
            })
            .expect("failed to spawn progress thread");

        Self {
            inner,
            thread: Some(thread),
            stop,
        }
    }

    /// Record that `delta` bytes were transferred.
    #[inline]
    pub fn update(&self, delta: u64) {
        self.inner.transferred.fetch_add(delta, Ordering::Relaxed);
    }

    /// Get bytes transferred so far.
    #[inline]
    pub fn bytes_transferred(&self) -> u64 {
        self.inner.transferred.load(Ordering::Relaxed)
    }

    /// Mark the progress as inactive (e.g. on error).
    pub fn deactivate(&self) {
        self.inner.active.store(false, Ordering::Release);
    }

    // ── Internal helpers ─────────────────────────────────────

    fn print_line(inner: &Inner) {
        let transferred = inner.transferred.load(Ordering::Relaxed);
        let elapsed = inner.start.elapsed();
        let secs = elapsed.as_secs_f64().max(0.01); // min 10ms window for speed

        let pct = if inner.total > 0 {
            (transferred as f64 / inner.total as f64 * 100.0).min(100.0)
        } else {
            0.0
        };

        let speed = transferred as f64 / secs;
        let speed_str = format_speed(speed);

        let elapsed_str = format_elapsed(elapsed);

        // Choose format: human-readable (MiB/KiB) or raw comma-separated bytes
        let size_str = if inner.human_readable {
            format_human(transferred)
        } else {
            format_comma(transferred)
        };

        // Build the output line (rsync-style with xfr#)
        let file_display = if !inner.file_name.is_empty() {
            let name = if inner.file_name.len() > 18 {
                format!(
                    "…{}",
                    &inner.file_name[inner.file_name.len().saturating_sub(17)..]
                )
            } else {
                inner.file_name.clone()
            };
            format!("{:>18}  ", name)
        } else {
            String::new()
        };

        let status = if transferred >= inner.total && inner.total > 0 {
            // File complete — show total file size
            let total_str = if inner.human_readable {
                format_human(inner.total)
            } else {
                format_comma(inner.total)
            };
            format!(
                "{}  {:>3.0}%  {:>10}  {}",
                total_str, 100.0, speed_str, elapsed_str,
            )
        } else {
            format!(
                "{}  {:>3.0}%  {:>10}  {}",
                size_str, pct, speed_str, elapsed_str,
            )
        };

        let xfr_info = if inner.file_index > 0 {
            if inner.total_files > 0 {
                let remaining = inner.total_files.saturating_sub(inner.file_index);
                format!(
                    " (xfr#{}, to-chk={}/{})",
                    inner.file_index, remaining, inner.total_files,
                )
            } else {
                // Total files unknown (e.g. receiver streaming mode)
                format!(" (xfr#{})", inner.file_index)
            }
        } else {
            String::new()
        };

        eprint!("\r{}{}{}", file_display, status, xfr_info);
    }
}

/// Drop signals the thread to stop and **waits for it to finish**,
/// ensuring the final progress line is flushed before the caller
/// continues.
impl Drop for FileProgress {
    fn drop(&mut self) {
        // Mark inactive so the thread stops its print loop
        self.inner.active.store(false, Ordering::Release);
        // Signal thread to exit
        let _ = self.stop.send(());
        // Wait for thread to finish (flushes final line)
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ── Formatting helpers ──────────────────────────────────────────

/// Format a number with comma separators (e.g. 1234567 → "1,234,567").
fn format_comma(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Format bytes-per-second to a human string (rsync-compatible: no space before unit).
fn format_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= 1_000_000_000.0 {
        format!("{:.2}GB/s", bytes_per_sec / 1_000_000_000.0)
    } else if bytes_per_sec >= 1_000_000.0 {
        format!("{:.2}MB/s", bytes_per_sec / 1_000_000.0)
    } else if bytes_per_sec >= 1_000.0 {
        format!("{:.2}KB/s", bytes_per_sec / 1_000.0)
    } else {
        format!("{:.0}B/s", bytes_per_sec)
    }
}

/// Format a byte count in human-readable binary units (KiB/MiB/GiB).
fn format_human(n: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = n as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{}{}", n, UNITS[unit_idx])
    } else if size >= 100.0 {
        format!("{:.0}{}", size, UNITS[unit_idx])
    } else if size >= 10.0 {
        format!("{:.1}{}", size, UNITS[unit_idx])
    } else {
        format!("{:.2}{}", size, UNITS[unit_idx])
    }
}

/// Format a duration:
/// - `< 1s` -> `999ms`
/// - `≥ 1s and < 60s` -> `1.5s` / `34.2s`
/// - `≥ 60s` -> `H:MM:SS`
fn format_elapsed(d: std::time::Duration) -> String {
    let total_ms = d.as_millis() as u64;
    if total_ms < 1000 {
        // Sub-second: show milliseconds
        format!("{}ms", total_ms)
    } else if total_ms < 60_000 {
        // 1s–59s: show seconds with one decimal
        let secs = total_ms as f64 / 1000.0;
        format!("{:.1}s", secs)
    } else {
        let secs = d.as_secs();
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        format!("{h}:{m:02}:{s:02}")
    }
}

// ── Tests ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_comma() {
        assert_eq!(format_comma(0), "0");
        assert_eq!(format_comma(1), "1");
        assert_eq!(format_comma(999), "999");
        assert_eq!(format_comma(1_000), "1,000");
        assert_eq!(format_comma(1_234_567), "1,234,567");
        assert_eq!(format_comma(1_000_000_000), "1,000,000,000");
    }

    #[test]
    fn test_format_speed() {
        assert_eq!(format_speed(0.0), "0B/s");
        assert_eq!(format_speed(500.0), "500B/s");
        assert_eq!(format_speed(1_500.0), "1.50KB/s");
        assert_eq!(format_speed(1_500_000.0), "1.50MB/s");
        assert_eq!(format_speed(1_500_000_000.0), "1.50GB/s");
    }

    #[test]
    fn test_format_human() {
        assert_eq!(format_human(0), "0B");
        assert_eq!(format_human(1), "1B");
        assert_eq!(format_human(999), "999B");
        assert_eq!(format_human(1024), "1.00KiB");
        assert_eq!(format_human(1536), "1.50KiB");
        assert_eq!(format_human(1_048_576), "1.00MiB");
        assert_eq!(format_human(1_073_741_824), "1.00GiB");
        assert_eq!(format_human(8_712_744), "8.31MiB");
    }

    #[test]
    fn test_format_elapsed() {
        let d = std::time::Duration::from_millis(0);
        assert_eq!(format_elapsed(d), "0ms");
        let d = std::time::Duration::from_millis(5);
        assert_eq!(format_elapsed(d), "5ms");
        let d = std::time::Duration::from_millis(934);
        assert_eq!(format_elapsed(d), "934ms");
        let d = std::time::Duration::from_millis(1_500);
        assert_eq!(format_elapsed(d), "1.5s");
        let d = std::time::Duration::from_millis(34_200);
        assert_eq!(format_elapsed(d), "34.2s");
        let d = std::time::Duration::from_secs(154);
        assert_eq!(format_elapsed(d), "0:02:34");
        let d = std::time::Duration::from_secs(3600 + 154);
        assert_eq!(format_elapsed(d), "1:02:34");
    }

    #[test]
    fn test_progress_start_disabled() {
        assert!(FileProgress::start(false, "x", 100, 1, 1, false).is_none());
    }

    #[test]
    fn test_progress_start_enabled() {
        let p = FileProgress::start(true, "test.bin", 1024, 1, 5, false);
        assert!(p.is_some());
        // Drop triggers thread stop + final print
    }

    #[test]
    fn test_progress_update() {
        let p = FileProgress::start(true, "test.bin", 1024, 1, 5, false).unwrap();
        p.update(512);
        assert_eq!(p.bytes_transferred(), 512);
    }

    #[test]
    fn test_progress_deactivate() {
        let p = FileProgress::start(true, "test.bin", 1024, 1, 5, false).unwrap();
        p.deactivate();
        // Drop should be clean even when deactivated
    }
}
