//! Delta matcher — finds which source chunks need updating.
//!
//! # Strategy
//!
//! A source chunk is considered "present" in the destination ONLY if
//! the destination content at the source chunk's offset matches the
//! source chunk's content byte-for-byte.
//!
//! This is the simplest correct approach: compare content at the same
//! byte offset. Chunks whose content differs (or are out of bounds)
//! are marked "missing" and need to be transferred.
//!
//! # Limitations
//!
//! - If content is inserted or deleted, ALL chunks from the shift
//!   point onward are marked missing even if their content exists
//!   elsewhere in the destination.
//! - This is correct but not maximally efficient. A full rsync-style
//!   matcher would reconstruct the file from matching blocks at any
//!   offset, but that requires a two-phase protocol.

use crate::scan::chunker::Chunk;

/// Delta matcher for offset-correct file synchronisation.
///
/// A chunk is "missing" if the destination does NOT have the same
/// content as the source at the same byte offset.
pub struct DeltaMatcher<'a> {
    /// Source file content.
    src_data: &'a [u8],
    /// Destination file content.
    dst_data: &'a [u8],
}

impl<'a> DeltaMatcher<'a> {
    /// Create a new matcher for the given source and destination data.
    #[must_use]
    pub fn new(src_data: &'a [u8], dst_data: &'a [u8]) -> Self {
        Self { src_data, dst_data }
    }

    /// Find source chunks whose content differs at the same offset in
    /// the destination.
    ///
    /// For each source chunk, we compare `dest[offset..offset+len]`
    /// against `src[offset..offset+len]`. If they match byte-for-byte,
    /// the chunk needs no transfer. Otherwise it is "missing".
    pub fn find_missing(&self, src_chunks: &[Chunk]) -> Vec<Chunk> {
        let mut missing = Vec::new();

        for src_chunk in src_chunks {
            let off = src_chunk.offset as usize;
            let len = src_chunk.length as usize;

            // Check bounds
            if off + len > self.src_data.len() || off + len > self.dst_data.len() {
                missing.push(src_chunk.clone());
                continue;
            }

            // Byte-level comparison at the same offset
            if self.src_data[off..off + len] == self.dst_data[off..off + len] {
                continue; // content matches → skip
            }

            // Content differs at this offset
            missing.push(src_chunk.clone());
        }

        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::xxhash;
    use crate::scan::chunker::Chunker;

    fn chunk_and_hash(data: &[u8], target: u64) -> Vec<Chunk> {
        let chunker = Chunker::new(data.len() as u64, target);
        let mut chunks = chunker.chunk_all(data);
        for c in &mut chunks {
            let start = c.offset as usize;
            let end = start + c.length as usize;
            c.hash = xxhash::xxh128(&data[start..end]);
        }
        chunks
    }

    #[test]
    fn test_identical_files_zero_missing() {
        let data = b"Hello, World! Test data for delta matcher. ".repeat(100);
        let chunks = chunk_and_hash(&data, 64);
        let matcher = DeltaMatcher::new(&data, &data);
        let missing = matcher.find_missing(&chunks);
        assert_eq!(missing.len(), 0, "identical files: 0 missing");
    }

    #[test]
    fn test_completely_different_all_missing() {
        let src = b"a".repeat(5000);
        let dst = b"b".repeat(5000);
        let chunks = chunk_and_hash(&src, 256);
        let matcher = DeltaMatcher::new(&src, &dst);
        let missing = matcher.find_missing(&chunks);
        assert_eq!(
            missing.len(),
            chunks.len(),
            "all chunks missing for different content"
        );
    }

    #[test]
    fn test_partial_change_some_missing() {
        let mut src = b"x".repeat(20_000);
        let dst = src.clone();
        for i in 0u8..10 {
            src[5000 + i as usize] = b'A' + i;
        }

        let chunks = chunk_and_hash(&src, 256);
        let matcher = DeltaMatcher::new(&src, &dst);
        let missing = matcher.find_missing(&chunks);

        assert!(
            !missing.is_empty(),
            "changed src should have missing chunks"
        );
        assert!(
            missing.len() <= 3,
            "should have few missing chunks near the change; missing={}",
            missing.len()
        );
    }

    #[test]
    fn test_change_only_start_correct() {
        let mut src = b"y".repeat(15_000);
        let dst = src.clone();
        src[..50].fill(b'A');

        let chunks = chunk_and_hash(&src, 256);
        let matcher = DeltaMatcher::new(&src, &dst);
        let missing = matcher.find_missing(&chunks);

        assert!(!missing.is_empty());
        assert!(
            missing.len() <= 2,
            "only first 1-2 chunks should be missing; got {}",
            missing.len()
        );
    }
}
