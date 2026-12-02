//! CLI argument parsing.
//!
//! Two modes:
//! - **Native** (`prsync source dest`): clap-based parser with prsync-style flags
//! - **Rsync-compat** (`prsync --rsync-compat ...`): rsync(1)-compatible parser
//!
//! URL scheme parsing:
//! - `prsync://host[:port]/path` — native protocol
//! - `rsync://host[:port]/module/path` — rsync compat
//! - `[user@]host:path` — SSH orchestrated (default for remote paths)

pub mod args;
pub mod compat;
pub mod rsync_args;
pub mod url;
