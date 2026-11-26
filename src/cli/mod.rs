//! CLI argument parsing.
//!
//! Two modes:
//! - **Native** (`prsync source dest`): clap-based parser with prsync-style flags
//! - **Rsync-compat** (`prsync --rsync-compat ...`): rsync(1)-compatible parser

pub mod args;
pub mod compat;
pub mod rsync_args;
