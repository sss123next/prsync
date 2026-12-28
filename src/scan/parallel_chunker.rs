//! Parallel-friendly content-defined chunking.
//!
//! Wraps [`Chunker`] (now powered by MothCDC) for parallel chunking
//! of large files.  MothCDC is already ~15–30× faster than the old
//! FastCDC via SIMD argmin over a 4-byte sliding window, but for
//! files well above the chunk size the extra parallelism can still
//! help — MothCDC's packed scanning inside repetitive regions also
//! benefits from smaller region size (faster repeated packed-scan
//! extent probes per worker).

use rayon::prelude::*;

use crate::scan::chunker::{Chunk, Chunker};

/// Chunker that splits large files into independent blocks and
/// chunks each block via [`Chunker`] (MothCDC) in parallel.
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
    /// sequential [`Chunker`].  For larger files, splits into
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
        let data = b"small".repeat(100);
        let chunker = ParallelChunker::new(data.len() as u64, 64);
        let chunks = chunker.chunk_all(&data);
        assert!(!chunks.is_empty());
    }

    #[test]
    fn test_parallel_matches_sequential_within_tolerance() {
        let data: Vec<u8> = (0..255u8).cycle().take(200_000).collect();

        let seq_chunker = Chunker::new(data.len() as u64, 1024);
        let seq_chunks = seq_chunker.chunk_all(&data);

        let par_chunker = ParallelChunker::new(data.len() as u64, 1024);
        let par_chunks = par_chunker.chunk_all(&data);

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

        let max_size = 2048u32; // target*2

        for c in &chunks {
            assert!(
                c.length <= max_size,
                "chunk too large: {} > {} (offset={})",
                c.length,
                max_size,
                c.offset,
            );
        }

        // Total data accounted for.
        let total: u64 = chunks.iter().map(|c| c.length as u64).sum();
        assert_eq!(total, data.len() as u64);
    }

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
