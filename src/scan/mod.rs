//! File scanning: directory walking, content-defined chunking,
//! and persistent chunk index.
//!
//! The chunker splits files into content-defined chunks using the
//! FastCDC algorithm, enabling efficient delta transfer.

pub mod chunker;
pub mod filter;
pub mod index;
pub mod parallel_chunker;
pub mod walker;
