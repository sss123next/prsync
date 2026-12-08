//! Prsync — high-performance rsync-compatible file synchronizer.
//!
//! This library provides the core building blocks for content-defined
//! chunking, hashing, delta matching, and file synchronisation.
//!
//! # Modules
//!
//! | Module | Description |
//! |--------|-------------|
//! | [`cli`]    | Argument parsing (native + rsync-compat) |
//! | [`daemon`] | Daemon/server mode — receiver side of the wire protocol |
//! | [`scan`]   | File tree walking, chunking, persistent index |
//! | [`hash`]   | Hashing algorithms (xxh128, BLAKE3) + SIMD dispatch |
//! | [`io`]     | Memory-mapped I/O, positional writes, preallocation |
//! | [`delta`]  | Chunk matching, diff, patching |
//! | [`transfer`] | Network protocol, transports, pipeline |

pub mod cli;
pub mod compat;
pub mod daemon;
pub mod delta;
pub mod hash;
pub mod io;
pub mod scan;
pub mod transfer;

pub mod bench;
pub mod bench_suite;
pub mod compress;
pub mod net;
pub mod tuner;
pub mod utils;

// Re-exports for public API convenience
pub use cli::args::Args;
pub use hash::HashAlgo;
pub use io::mmap_io::MappedFile;
pub use io::positional::PositionalWriter;
pub use scan::chunker::{Chunk, Chunker};
