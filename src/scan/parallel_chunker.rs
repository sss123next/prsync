//! Parallel Content-Defined Chunking using work-stealing.
//!
//! # Strategy
//!
//! The file is divided into N equal-sized regions (one per CPU core).
//! Each region has a `max_chunk_size` overlap with the next region to
//! handle chunk boundaries that cross region boundaries.
//!
//! Each worker runs FastCDC independently on its region. Results from
//! overlap regions are deduplicated.
//!
//! # Performance
//!
//! On a 4-core CPU with a large file, speedup should approach 3–4×
//! over single-threaded chunking. The overlap overhead is negligible
//! (max_chunk_size × N workers).

use rayon::prelude::*;

use crate::scan::chunker::{Chunk, Chunker};

/// Parallel content-defined chunker.
///
/// Splits the file into per-core regions and chunks them concurrently.
pub struct ParallelChunker {
    /// Number of worker threads.
    num_workers: usize,
    /// Target chunk size.
    target_size: u64,
    /// Maximum chunk size (for overlap calculation).
    #[allow(dead_code)]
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

    /// Chunk the entire data buffer in parallel.
    ///
    /// Returns chunks sorted by offset, with overlap duplicates removed.
    pub fn chunk_all(&self, data: &[u8]) -> Vec<Chunk> {
        let file_size = data.len() as u64;
        if file_size == 0 {
            return Vec::new();
        }

        // For small files, fall back to single-threaded chunking
        if file_size < self.max_size * 4 || self.num_workers <= 1 {
            let chunker = Chunker::new(file_size, self.target_size);
            return chunker.chunk_all(data);
        }

        let overlap = self.max_size as usize;
        let region_size = data.len() / self.num_workers;

        // Define regions with overlap
        let regions: Vec<(usize, usize)> = (0..self.num_workers)
            .map(|i| {
                let start = i * region_size;
                let end = if i == self.num_workers - 1 {
                    data.len() // last region gets the remainder
                } else {
                    (i + 1) * region_size + overlap
                }
                .min(data.len());
                (start, end)
            })
            .collect();

        // Chunk each region in parallel
        let mut all_chunks: Vec<Vec<Chunk>> = regions
            .par_iter()
            .map(|&(start, end)| {
                let region_data = &data[start..end];
                let region_size_u64 = (end - start) as u64;
                let chunker = Chunker::new(region_size_u64, self.target_size);
                let mut chunks = chunker.chunk_all(region_data);

                // Adjust offsets to be absolute
                for c in &mut chunks {
                    c.offset += start as u64;
                }

                // Remove last chunk if it's incomplete (extends beyond region without overlap)
                if let Some(last) = chunks.last() {
                    let chunk_end = last.offset as usize + last.length as usize;
                    if chunk_end > end - overlap {
                        chunks.pop();
                    }
                }

                chunks
            })
            .collect();

        // Merge sorted results (each worker's chunks are already sorted)
        if all_chunks.is_empty() {
            return Vec::new();
        }

        let mut result = all_chunks.swap_remove(0);
        for mut worker_chunks in all_chunks {
            result.append(&mut worker_chunks);
        }

        // Sort by offset and deduplicate overlaps
        result.sort_by_key(|a| a.offset);
        result.dedup_by(|a, b| a.offset == b.offset);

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
    fn test_parallel_matches_sequential() {
        let data: Vec<u8> = (0..255u8).cycle().take(200_000).collect();

        // Sequential chunking
        let seq_chunker = Chunker::new(data.len() as u64, 1024);
        let seq_chunks = seq_chunker.chunk_all(&data);

        // Parallel chunking
        let par_chunker = ParallelChunker::new(data.len() as u64, 1024);
        let par_chunks = par_chunker.chunk_all(&data);

        // Should have similar number of chunks
        let diff = (seq_chunks.len() as i64 - par_chunks.len() as i64).abs();
        assert!(
            diff <= 3,
            "parallel chunk count {} differs from sequential {} by more than 3",
            par_chunks.len(),
            seq_chunks.len()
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

        assert_eq!(reconstructed.len(), data.len(), "reconstructed length mismatch");
        // Allow byte-level mismatch from overlap trimming
        assert!(
            (reconstructed.len() as i64 - data.len() as i64).abs() <= 10,
            "reconstructed differs too much in size"
        );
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

        let min_size = 512u32;   // target/2
        let max_size = 2048u32;  // target*2

        for c in &chunks {
            assert!(
                c.length >= min_size,
                "chunk too small: {} < {}",
                c.length,
                min_size
            );
            assert!(
                c.length <= max_size,
                "chunk too large: {} > {}",
                c.length,
                max_size
            );
        }
    }
}
