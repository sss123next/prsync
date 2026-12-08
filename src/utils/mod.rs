//! Utility modules: exit codes, statistics, signal handling, progress bar.
//!
//! These are used by the CLI entry points (main.rs, daemon.rs) and the
//! transfer pipeline to provide rsync-compatible user-facing output
//! and behaviour.

pub mod delete;
pub mod dir_meta;
pub mod exit_code;
pub mod progress;
pub mod signal;
pub mod stats;
