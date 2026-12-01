//! Filesystem I/O: memory-mapped reads, positional writes,
//! preallocation, and optional io_uring.
//!
//! # Safety
//!
//! The `mmap_io` module uses `unsafe` for raw pointer dereferencing
//! of memory-mapped regions. All safety preconditions are documented
//! with `// SAFETY:` comments per project policy.

pub mod mmap_io;
pub mod positional;
pub mod prealloc;
pub mod profiler;
pub mod uring;
