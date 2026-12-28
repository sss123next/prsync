//! File scanning: directory walking, content-defined chunking (MothCDC),
//! and persistent chunk index.

pub mod chunker;
pub mod filter;
pub mod index;
pub mod moth_chunker;
pub mod parallel_chunker;
pub mod walker;
