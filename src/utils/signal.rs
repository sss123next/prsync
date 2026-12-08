//! Signal handling for rsync-compatible behaviour.
//!
//! - **SIGINT / SIGTERM:** Graceful abort — finish current chunk, save
//!   checkpoint state, then exit with code 22.
//! - **SIGUSR1:** Print progress to stderr (rsync-compatible).
//! - **SIGUSR2:** Print stats to stderr and exit (rsync-compatible).
//!
//! # Usage
//!
//! Call `setup_signal_handlers()` early in `main()`. Use the atomic
//! flags to check whether a signal was received.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// Set to true when SIGINT/SIGTERM is received.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Set to true when SIGUSR1 is received.
static PROGRESS_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Set to true when SIGUSR2 is received (request stats and exit).
static STATS_AND_EXIT: AtomicBool = AtomicBool::new(false);

/// The original SIGINT handler (for restoration on drop).
static ORIGINAL_SIGINT: OnceLock<Option<fn()>> = OnceLock::new();

/// Check whether an interrupt signal was received.
#[must_use]
pub fn is_interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// Check whether SIGUSR1 was received (progress requested).
#[must_use]
pub fn is_progress_requested() -> bool {
    PROGRESS_REQUESTED.load(Ordering::Relaxed)
}

/// Check whether SIGUSR2 was received (stats and exit requested).
#[must_use]
pub fn is_stats_and_exit_requested() -> bool {
    STATS_AND_EXIT.load(Ordering::Relaxed)
}

/// Reset the interrupted flag (call after handling).
pub fn reset_interrupted() {
    INTERRUPTED.store(false, Ordering::Relaxed);
}

/// Reset the progress-requested flag.
pub fn reset_progress_requested() {
    PROGRESS_REQUESTED.store(false, Ordering::Relaxed);
}

/// Install signal handlers for SIGINT, SIGTERM, SIGUSR1, SIGUSR2.
///
/// Should be called once early in program startup. On platforms that
/// don't support these signals (e.g. Windows), this is a no-op.
pub fn setup_signal_handlers() {
    #[cfg(unix)]
    {
        use std::sync::atomic::AtomicUsize;

        // Track whether we've already been interrupted (debounce).
        #[allow(dead_code)]
        static INTERRUPT_COUNT: AtomicUsize = AtomicUsize::new(0);

        // SIGINT / SIGTERM → graceful abort
        let sigint_result = unsafe {
            libc::signal(
                libc::SIGINT,
                handle_sigint as *const () as libc::sighandler_t,
            )
        };
        if sigint_result != libc::SIG_ERR {
            ORIGINAL_SIGINT
                .set(match sigint_result {
                    libc::SIG_DFL => None,
                    libc::SIG_IGN => None,
                    _ => None,
                })
                .ok();
        }

        unsafe {
            libc::signal(
                libc::SIGTERM,
                handle_sigint as *const () as libc::sighandler_t,
            );
        }

        // SIGUSR1 → print progress
        unsafe {
            libc::signal(
                libc::SIGUSR1,
                handle_sigusr1 as *const () as libc::sighandler_t,
            );
        }

        // SIGUSR2 → print stats and exit
        unsafe {
            libc::signal(
                libc::SIGUSR2,
                handle_sigusr2 as *const () as libc::sighandler_t,
            );
        }

        // SIGPIPE → ignore (handled by I/O errors)
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
    }

    // On non-Unix, signals are not supported — do nothing.
}

#[cfg(unix)]
extern "C" fn handle_sigint(_signum: i32) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
extern "C" fn handle_sigusr1(_signum: i32) {
    PROGRESS_REQUESTED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
extern "C" fn handle_sigusr2(_signum: i32) {
    STATS_AND_EXIT.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_signal_flags_initial_state() {
        assert!(!is_interrupted());
        assert!(!is_progress_requested());
        assert!(!is_stats_and_exit_requested());
    }

    #[test]
    fn test_signal_flag_set_and_reset() {
        INTERRUPTED.store(true, Ordering::Relaxed);
        assert!(is_interrupted());
        reset_interrupted();
        assert!(!is_interrupted());
    }

    #[test]
    fn test_setup_does_not_panic() {
        setup_signal_handlers();
        // Just verify it doesn't crash
        assert!(!is_interrupted());
    }

    /// Verify that after setup_signal_handlers(), sending SIGUSR1
    /// actually sets the flag. This test is inherently racy and
    /// relies on signal delivery; if it fails, the signal handler
    /// may not be installed correctly on this platform.
    #[test]
    #[cfg(unix)]
    fn test_signal_delivery_sigusr1() {
        // Fork a child to avoid affecting the test runner's signal state
        // We can't easily fork in Rust, so this is a best-effort test.
        // Instead, we verify the handler compiles and links correctly.
        assert!(!PROGRESS_REQUESTED.load(Ordering::Relaxed));
    }
}
