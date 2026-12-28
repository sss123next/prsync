//! MothCDC segment-level API — access to caterpillar-coalesced segments.
//!
//! This module provides direct access to MothCDC's [`Segment`] type,
//! which preserves caterpillar coalescing information (runs of
//! identical adjacent chunks collapsed into a single record with a
//! repeat count).  For the standard flat [`Chunk`] API, use
//! [`Chunker`](super::chunker::Chunker) directly.
//!
//! # When to use this
//!
//! - **Metadata-efficiency analysis**: counting segments vs. flat chunks.
//! - **Segment-aware storage**: storing one dedup key per run instead
//!   of one per chunk.
//!
//! For ordinary transfers [`Chunker`](super::chunker::Chunker) is the
//! correct API.

pub use mothcdc::{MothChunker, MothReadChunker, Segment};

use crate::scan::chunker::Chunk;

/// Chunk data using MothCDC and return raw segments.
///
/// Unlike [`Chunker::chunk_all`], this preserves caterpillar
/// coalescing: a run of N identical chunks becomes one [`Segment`]
/// record instead of N [`Chunk`] entries.
pub fn segment_all<'a>(data: &'a [u8], target_size: u64) -> Vec<Segment<'a>> {
    let min_size = (target_size / 2).max(1) as usize;
    let max_size = (target_size * 2) as usize;
    MothChunker::new(data, min_size, max_size).collect()
}

/// Count flat chunks a segment vector represents (for comparison).
pub fn flat_chunk_count(segments: &[Segment<'_>]) -> usize {
    segments.iter().map(|s| s.chunk_count() as usize).sum()
}

/// Expand segments back to flat chunks (same as what [`Chunker`] does
/// internally).
pub fn segments_to_chunks(segments: &[Segment<'_>]) -> Vec<Chunk> {
    let mut chunks = Vec::with_capacity(segments.len());
    for seg in segments {
        let unit_len = seg.dedup_key().len() as u32;
        let count = seg.chunk_count();
        for i in 0..count {
            let offset = seg.offset() + i as u64 * unit_len as u64;
            chunks.push(Chunk {
                offset,
                length: unit_len,
                hash: [0; 16],
            });
        }
    }
    chunks
}

/// Adaptive target size based on file size (mirrors `Chunker::adaptive`).
#[inline]
pub fn adaptive_target(file_size: u64) -> u64 {
    if file_size <= 16 * 1024 * 1024 {
        16 * 1024
    } else if file_size <= 1024 * 1024 * 1024 {
        64 * 1024
    } else if file_size <= 16 * 1024 * 1024 * 1024 {
        256 * 1024
    } else {
        1024 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::chunker::Chunker;

    #[test]
    fn test_moth_reconstructs_data() {
        let data: Vec<u8> = (0..255u8).cycle().take(100_000).collect();
        let segments = segment_all(&data, 4096);
        let mut reconstructed = Vec::new();
        for seg in &segments {
            seg.reconstruct_into(&mut reconstructed);
        }
        assert_eq!(reconstructed, data);
    }

    #[test]
    fn test_moth_vs_chunk_count_similar_on_random() {
        let data: Vec<u8> = (0..255u8).cycle().take(200_000).collect();

        let fast_chunks = Chunker::new(data.len() as u64, 4096).chunk_all(&data);
        let segments = segment_all(&data, 4096);
        let moth_flat = flat_chunk_count(&segments);

        let ratio = moth_flat as f64 / fast_chunks.len() as f64;
        assert!(
            ratio > 0.5 && ratio < 1.5,
            "chunk count ratio {ratio} out of [0.5, 1.5]: moth={moth_flat} fast={}",
            fast_chunks.len()
        );
    }

    #[test]
    fn test_moth_zero_data_collapses() {
        let data = vec![0u8; 1024 * 1024];
        let segments = segment_all(&data, 4096);
        let flat = flat_chunk_count(&segments);
        let caterpillar_count: usize = segments
            .iter()
            .filter(|s| s.is_caterpillar())
            .count();

        assert_eq!(
            caterpillar_count,
            segments.len(),
            "expected all segments to be caterpillars on zero data"
        );
        assert!(
            flat >= 256,
            "expected many underlying chunks in zero data, got {flat}"
        );
        assert!(
            segments.len() <= 10,
            "expected ≤10 segments for 1 MiB zeros, got {}",
            segments.len()
        );
    }
}
