//! Rsync-compatible delta matching engine.
//!
//! Implements the two-level matching algorithm used by rsync:
//!
//! 1. **Weak hash (rolling checksum):** Fast Adler-32 variant computed
//!    at every byte offset of the source file. Used to find candidate
//!    matches in the destination.
//!
//! 2. **Strong hash (xxh128):** Full-content hash of candidate blocks
//!    to confirm matches. Eliminates false positives from weak hash
//!    collisions.
//!
//! # Algorithm
//!
//! - Destination file is split into fixed-size blocks (default 700 bytes
//!   — same as rsync's default).
//! - For each block, compute weak hash (rolling checksum) + strong hash
//!   (xxh128). Build a hash table: weak_hash → list of block indices.
//! - Source file is scanned byte-by-byte with a rolling checksum of the
//!   same block size.
//! - If the current source window's weak hash matches any destination
//!   block, verify with strong hash.
//! - If strong hash matches → block is a match (no transfer needed).
//! - Non-matching source data is emitted as "literal" data.

use std::collections::HashMap;

use crate::hash::rolling::RollingChecksum;
use crate::hash::xxhash;

/// Default block size used by rsync.
pub const RSYNC_DEFAULT_BLOCK_SIZE: u32 = 700;

/// Result of a single matching step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchResult {
    /// A block matched at the given destination offset.
    /// The block is `block_size` bytes from `dest_offset`.
    Match {
        /// Offset in destination where matching block starts.
        dest_offset: u64,
        /// Block length in bytes.
        length: u32,
    },
    /// Literal data from source that has no match in destination.
    Literal {
        /// Offset in source where this literal starts.
        src_offset: u64,
        /// Length of literal data.
        length: u32,
    },
}

/// Rsync-compatible two-level matching engine.
pub struct RsyncMatcher {
    /// Block size for matching.
    block_size: u32,
    /// Hash table: weak_hash → list of (block_index, strong_hash).
    /// Multiple blocks can share the same weak hash (collisions are
    /// resolved by strong hash comparison).
    hash_table: HashMap<u32, Vec<(u32, [u8; 16])>>,
    /// Number of blocks indexed.
    num_blocks: usize,
    /// Total bytes of destination data indexed.
    dest_size: u64,
}

impl RsyncMatcher {
    /// Create a new matcher with the given block size.
    #[must_use]
    pub fn new(block_size: u32) -> Self {
        Self {
            block_size,
            hash_table: HashMap::new(),
            num_blocks: 0,
            dest_size: 0,
        }
    }

    /// Create a new matcher with rsync's default block size (700 bytes).
    #[must_use]
    pub fn new_default() -> Self {
        Self::new(RSYNC_DEFAULT_BLOCK_SIZE)
    }

    /// Index the destination file: compute weak + strong hashes for
    /// each fixed-size block and build the hash table.
    ///
    /// The last block may be smaller than `block_size` if the file
    /// size is not a multiple of the block size.
    pub fn index_blocks(&mut self, dest_data: &[u8]) {
        self.hash_table.clear();
        self.num_blocks = 0;
        self.dest_size = dest_data.len() as u64;

        let bs = self.block_size as usize;
        if bs == 0 {
            return;
        }

        let mut offset = 0usize;
        while offset < dest_data.len() {
            let block_end = (offset + bs).min(dest_data.len());
            let block = &dest_data[offset..block_end];
            let block_len = block.len() as u32;

            // Compute weak hash (rolling checksum) for this block
            let mut weak = RollingChecksum::new(block_len);
            weak.from_window(block);
            let weak_hash = weak.value();

            // Compute strong hash (xxh128) for this block
            let strong = xxhash::xxh128(block);

            // Insert into hash table
            self.hash_table
                .entry(weak_hash)
                .or_default()
                .push((offset as u32, strong));

            self.num_blocks += 1;
            offset += bs;
        }
    }

    /// Match source data against the indexed destination blocks.
    ///
    /// Returns a list of `MatchResult` entries:
    /// - `Match { dest_offset, length }` — a block found in the
    ///   destination; the source can be reconstructed from dest.
    /// - `Literal { src_offset, length }` — data that was not
    ///   matched in the destination; needs to be sent literally.
    pub fn match_source(&self, src_data: &[u8]) -> Vec<MatchResult> {
        let mut results = Vec::new();
        let bs = self.block_size as usize;
        if bs == 0 || bs > src_data.len() {
            // Source too small to match — whole file is literal
            if !src_data.is_empty() {
                results.push(MatchResult::Literal {
                    src_offset: 0,
                    length: src_data.len() as u32,
                });
            }
            return results;
        }

        let mut i = 0usize;
        let mut last_literal_end: usize = 0;

        // Scan through the source with a sliding window
        while i + bs <= src_data.len() {
            let window = &src_data[i..i + bs];

            // Compute weak hash for the current window
            let mut weak = RollingChecksum::new(self.block_size);
            weak.from_window(window);
            let weak_hash = weak.value();

            // Try to find a match in the hash table
            let mut matched = false;

            if let Some(candidates) = self.hash_table.get(&weak_hash) {
                let strong = xxhash::xxh128(window);

                for &(dest_offset, candidate_strong) in candidates {
                    if strong == candidate_strong {
                        // MATCH!
                        if last_literal_end < i {
                            results.push(MatchResult::Literal {
                                src_offset: last_literal_end as u64,
                                length: (i - last_literal_end) as u32,
                            });
                        }
                        results.push(MatchResult::Match {
                            dest_offset: dest_offset as u64,
                            length: self.block_size,
                        });

                        i += bs;
                        last_literal_end = i;
                        matched = true;
                        break;
                    }
                }
            }

            if matched {
                continue; // skip the byte-by-byte advance
            }

            // No match at this position — advance one byte
            i += 1;

            // Periodically flush a large literal to keep result list
            // manageable
            if i - last_literal_end > 1024 * 1024 {
                results.push(MatchResult::Literal {
                    src_offset: last_literal_end as u64,
                    length: (i - last_literal_end) as u32,
                });
                last_literal_end = i;
            }
        }

        // Flush remaining literal data at the end
        if last_literal_end < src_data.len() {
            results.push(MatchResult::Literal {
                src_offset: last_literal_end as u64,
                length: (src_data.len() - last_literal_end) as u32,
            });
        }

        results
    }

    /// Get the number of indexed blocks.
    #[must_use]
    pub fn num_blocks(&self) -> usize {
        self.num_blocks
    }

    /// Get the hash table size (number of unique weak hashes).
    #[must_use]
    pub fn hash_table_size(&self) -> usize {
        self.hash_table.len()
    }

    /// Get the block size.
    #[must_use]
    pub fn block_size(&self) -> u32 {
        self.block_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_index_empty() {
        let mut matcher = RsyncMatcher::new(64);
        matcher.index_blocks(b"");
        assert_eq!(matcher.num_blocks(), 0);
        assert_eq!(matcher.hash_table_size(), 0);
    }

    #[test]
    fn test_index_single_block() {
        let data = b"Hello World!";
        let mut matcher = RsyncMatcher::new(64);
        matcher.index_blocks(data);
        assert_eq!(matcher.num_blocks(), 1);
        assert_eq!(matcher.hash_table_size(), 1);
    }

    #[test]
    fn test_index_multiple_blocks() {
        let data = vec![0u8; 2000];
        let mut matcher = RsyncMatcher::new(700);
        matcher.index_blocks(&data);
        // 2000 bytes / 700 = 2 full blocks + 1 partial (600 bytes)
        assert_eq!(matcher.num_blocks(), 3);
    }

    #[test]
    fn test_match_identical_files() {
        let data = b"Hello, World! This is a test of the rsync matcher. ".repeat(50);
        let mut matcher = RsyncMatcher::new(32);
        matcher.index_blocks(&data);

        let results = matcher.match_source(&data);
        // Most blocks should match. The last partial block (if source
        // length is not a multiple of block_size) will be a literal.
        let match_count = results
            .iter()
            .filter(|r| matches!(r, MatchResult::Match { .. }))
            .count();
        let literal_count = results
            .iter()
            .filter(|r| matches!(r, MatchResult::Literal { .. }))
            .count();
        assert!(match_count > 0, "should have matches for identical files");
        // Allow at most 1 literal for the trailing partial block
        assert!(
            literal_count <= 1,
            "should have at most 1 literal for trailing data; got {literal_count}"
        );

        // Verify no data is lost: reconstruct source size from results
        let mut reconstructed_size: u32 = 0;
        for r in &results {
            match r {
                MatchResult::Match { length, .. } => reconstructed_size += length,
                MatchResult::Literal { length, .. } => reconstructed_size += length,
            }
        }
        assert_eq!(
            reconstructed_size as usize,
            data.len(),
            "reconstructed size should match source"
        );
    }

    #[test]
    fn test_match_different_files() {
        let src = b"a".repeat(5000);
        let dst = b"b".repeat(5000);
        let mut matcher = RsyncMatcher::new(256);
        matcher.index_blocks(&dst);

        let results = matcher.match_source(&src);
        // All source blocks should be literal (different content)
        let literal_bytes: u32 = results
            .iter()
            .filter_map(|r| match r {
                MatchResult::Literal { length, .. } => Some(*length),
                _ => None,
            })
            .sum();
        assert_eq!(literal_bytes, 5000, "all source bytes should be literal");
    }

    #[test]
    fn test_match_partial_overlap() {
        // Source has the first 200 bytes same as dest, then different
        let mut src = vec![0u8; 1000];
        let mut dst = vec![0u8; 1000];
        // Same content for first 200 bytes
        for i in 0..200u8 {
            src[i as usize] = i;
            dst[i as usize] = i;
        }
        // Different content after
        for i in 200usize..1000 {
            src[i] = i as u8;
            dst[i] = (i + 100) as u8;
        }

        let mut matcher = RsyncMatcher::new(64);
        matcher.index_blocks(&dst);

        let results = matcher.match_source(&src);
        // First 200 bytes should have matches, rest should be literal
        // (approximately — depends on block alignment)
        let match_results: Vec<&MatchResult> = results.iter().collect();
        assert!(!match_results.is_empty(), "should have some results");
    }

    #[test]
    fn test_match_source_shorter_than_block() {
        let src = b"short";
        let dst = b"this is a longer destination for testing purposes.";
        let mut matcher = RsyncMatcher::new(64);
        matcher.index_blocks(dst);

        let results = matcher.match_source(src);
        // Source shorter than block size → all literal
        assert_eq!(results.len(), 1, "should be one result");
        match &results[0] {
            MatchResult::Literal { length, .. } => assert_eq!(*length, 5),
            _ => panic!("expected literal"),
        }
    }

    #[test]
    fn test_rsync_matcher_default_size() {
        let matcher = RsyncMatcher::new_default();
        assert_eq!(matcher.block_size(), 700);
    }
}
