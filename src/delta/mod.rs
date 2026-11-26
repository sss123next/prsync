//! Delta matching: finding common chunks between source and destination.
//!
//! The matcher uses a two-level strategy (like rsync):
//!
//! 1. **Level 1 — Weak rolling hash (Adler-32):** Fast O(1) per-byte update
//!    to find candidate match positions in the destination.
//! 2. **Level 2 — Strong hash (xxh128):** Full content verification of
//!    candidates to confirm a match.
//!
//! This allows matching source chunks at any offset in the destination,
//! not just at content-defined chunk boundaries.

pub mod matcher;
pub mod patch;
pub mod rsync_matcher;
