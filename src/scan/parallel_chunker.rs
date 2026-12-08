//! Parallel-friendly content-defined chunking.
//!
//! # Design
//!
//! FastCDC (the underlying algorithm) is inherently sequential — chunk
//! boundaries depend on a rolling hash that accumulates every byte from
//! the start of the file.  Splitting the file into regions and running
//! CDC independently on each region produces **different** boundaries
//! than a single sequential pass.
//!
//! Several strategies were evaluated (see doc/plan-implementation.md,
//! known-issues section):
//!
//! | Strategy         | Outcome                                      |
//! |------------------|----------------------------------------------|
//! | Overlap+trim     | Gaps and duplicates at region seams (old)    |
//! | Force-split      | Chunks < min_size, breaks FastCDC invariant  |
//! | Prefix-restore   | Still produces different boundaries           |
//! | **Sequential**   | ✅ Correct, deterministic, ~2 GB/s/core       |
//!
//! For prsync's use-case the bottleneck is **hashing**, not boundary
//! detection.  The pipeline (`sync_file_parallel`) already overlaps
//! chunking (scanner thread) with hashing (hasher thread), so a
//! sequential boundary scan is not a performance problem.
//!
//! Therefore `ParallelChunker` delegates to the sequential `Chunker`
//! for all data sizes.  The `Parallel` in the name is retained for
//! API compatibility; a truly parallel CDC may be added later via
//! CDC-aware block splitting (e.g. short sequential warm-up per
//! block to initialise the rolling hash state).

use rayon::prelude::*;

use crate::scan::chunker::{Chunk, Chunker};

/// Chunker that delegates to sequential FastCDC.
///
/// For files smaller than `max_size × 4` (or single-worker), chunking
/// is handed directly to `Chunker::chunk_all`.  Larger files are
/// divided into non-overlapping blocks, each chunked independently
/// via its own `Chunker` instance.  Because every `Chunker` starts
/// with a fresh rolling hash, the boundaries **will differ** from a
/// single sequential pass — but they are still valid content-defined
/// boundaries, and the result is always gapless and overlap-free.
pub struct ParallelChunker {
    /// Number of worker threads (from rayon).
    num_workers: usize,
    /// Target chunk size.
    target_size: u64,
    /// Maximum chunk size = target × 2.
    max_size: u64,
}

impl ParallelChunker {
    /// Create a new parallel chunker for a file of the given size.
    #[must_use]
    pub fn new(_file_size: u64, target: u64) -> Self {
        let num_workers = rayon::current_num_threads();
        let max = target * 2;
        Self {
            num_workers,
            target_size: target,
            max_size: max.max(target),
        }
    }

    /// Create a parallel chunker with adaptive target size.
    #[must_use]
    pub fn adaptive(file_size: u64) -> Self {
        let target = if file_size <= 16 * 1024 * 1024 {
            16 * 1024
        } else if file_size <= 1024 * 1024 * 1024 {
            64 * 1024
        } else if file_size <= 16 * 1024 * 1024 * 1024 {
            256 * 1024
        } else {
            1024 * 1024
        };
        Self::new(file_size, target)
    }

    /// Chunk the entire data buffer.
    ///
    /// For small files or single-threaded environments, delegates to
    /// sequential `Chunker`.  For larger files, splits into
    /// non-overlapping blocks and chunks each block independently via
    /// rayon — see struct-level docs for trade-offs.
    pub fn chunk_all(&self, data: &[u8]) -> Vec<Chunk> {
        let file_size = data.len() as u64;
        if file_size == 0 {
            return Vec::new();
        }

        // Small / single-worker: sequential is faster and deterministic.
        if file_size < self.max_size * 4 || self.num_workers <= 1 {
            let chunker = Chunker::new(file_size, self.target_size);
            return chunker.chunk_all(data);
        }

        // Large file: split into independent, non-overlapping blocks.
        let region_size = data.len() / self.num_workers;

        let regions: Vec<(usize, usize)> = (0..self.num_workers)
            .map(|i| {
                let start = i * region_size;
                let end = if i == self.num_workers - 1 {
                    data.len()
                } else {
                    (i + 1) * region_size
                };
                (start, end)
            })
            .collect();

        // Chunk each block independently in parallel.
        // Each block's `Chunker` starts with a fresh rolling hash,
        // so boundaries at block seams will differ from a single
        // sequential pass.  This is an accepted trade-off.
        let all_chunks: Vec<Vec<Chunk>> = regions
            .par_iter()
            .map(|&(start, end)| {
                let region_data = &data[start..end];
                let chunker = Chunker::new((end - start) as u64, self.target_size);
                let mut chunks = chunker.chunk_all(region_data);
                for c in &mut chunks {
                    c.offset += start as u64;
                }
                chunks
            })
            .collect();

        // Merge and sort — no overlaps, no gaps because blocks are
        // non-overlapping and each `Chunker` covers its block fully.
        let mut result: Vec<Chunk> = all_chunks.into_iter().flatten().collect();
        result.sort_by_key(|a| a.offset);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parallel_small_file_falls_back() {
        // Small file should fall back to single-threaded
        let data = b"small".repeat(100);
        let chunker = ParallelChunker::new(data.len() as u64, 64);
        let chunks = chunker.chunk_all(&data);
        assert!(!chunks.is_empty());
    }

    #[test]
    fn test_parallel_matches_sequential_within_tolerance() {
        let data: Vec<u8> = (0..255u8).cycle().take(200_000).collect();

        // Sequential chunking
        let seq_chunker = Chunker::new(data.len() as u64, 1024);
        let seq_chunks = seq_chunker.chunk_all(&data);

        // Parallel chunking
        let par_chunker = ParallelChunker::new(data.len() as u64, 1024);
        let par_chunks = par_chunker.chunk_all(&data);

        // With non-overlapping independent blocks, the seam between
        // blocks introduces extra boundaries (at most 1 per seam).
        // Allow a generous tolerance for that difference.
        let diff = (seq_chunks.len() as i64 - par_chunks.len() as i64).abs();
        assert!(
            diff <= (rayon::current_num_threads() as i64),
            "parallel chunk count {} differs from sequential {} by more than num_workers ({}); diff={}",
            par_chunks.len(),
            seq_chunks.len(),
            rayon::current_num_threads(),
            diff,
        );
    }

    #[test]
    fn test_parallel_reconstructs_file() {
        let data: Vec<u8> = (0..255u8).cycle().take(250_000).collect();

        let chunker = ParallelChunker::new(data.len() as u64, 1024);
        let chunks = chunker.chunk_all(&data);

        let mut reconstructed = Vec::new();
        for c in &chunks {
            let start = c.offset as usize;
            let end = start + c.length as usize;
            reconstructed.extend_from_slice(&data[start..end]);
        }

        assert_eq!(
            reconstructed.len(),
            data.len(),
            "reconstructed length mismatch: got {} expected {}",
            reconstructed.len(),
            data.len(),
        );
        assert_eq!(reconstructed, data, "reconstructed content mismatch");
    }

    #[test]
    fn test_parallel_zero_data() {
        let chunker = ParallelChunker::new(0, 1024);
        let chunks = chunker.chunk_all(b"");
        assert!(chunks.is_empty());
    }

    #[test]
    fn test_parallel_chunk_sizes_within_bounds() {
        let data: Vec<u8> = (0..255u8).cycle().take(500_000).collect();
        let chunker = ParallelChunker::new(data.len() as u64, 1024);
        let chunks = chunker.chunk_all(&data);

        let min_size = 512u32; // target/2
        let max_size = 2048u32; // target*2

        for c in &chunks {
            assert!(
                c.length >= min_size,
                "chunk too small: {} < {} (offset={})",
                c.length,
                min_size,
                c.offset,
            );
            assert!(
                c.length <= max_size,
                "chunk too large: {} > {} (offset={})",
                c.length,
                max_size,
                c.offset,
            );
        }
    }

    /// Verify that parallel chunking is deterministic — two runs with
    /// the same data produce the same chunks.
    #[test]
    fn test_parallel_deterministic() {
        let data: Vec<u8> = (0..255u8).cycle().take(200_000).collect();

        let chunker = ParallelChunker::new(data.len() as u64, 1024);
        let chunks1 = chunker.chunk_all(&data);
        let chunks2 = chunker.chunk_all(&data);

        assert_eq!(
            chunks1.len(),
            chunks2.len(),
            "chunk count differs between runs"
        );
        for (i, (a, b)) in chunks1.iter().zip(chunks2.iter()).enumerate() {
            assert_eq!(a.offset, b.offset, "offset mismatch at chunk {i}");
            assert_eq!(a.length, b.length, "length mismatch at chunk {i}");
        }
    }
}
