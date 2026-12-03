//! Content-Defined Chunking using the FastCDC algorithm.
//!
//! FastCDC (Fast Content-Defined Chunking) uses a gear hash rolling
//! window to produce chunk boundaries aligned with content, not byte
//! positions. This means inserting or deleting bytes only affects
//! surrounding chunks rather than invalidating all subsequent hashes.
//!
//! # Algorithm properties
//!
//! - Target chunk size with ±50% variation (min = target/2, max = target×2)
//! - Gear-hash based rolling window (single u64, table lookup, no branching)
//! - Content-defined boundaries: same data → same boundaries everywhere
//! - Adaptive target size: smaller chunks for small files, larger for big files
//!
//! # Future optimisation
//!
//! **MothCDC / caterpillar layer** (Berger 2025): merge runs of identical
//! adjacent chunks into one chunk + repetition count. Reduces metadata by
//! up to 96% on sparse/VM image data. See: russellromney/mothcdc.

use std::ops::Range;

/// A single content-defined chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// Offset of this chunk in the source file.
    pub offset: u64,
    /// Length of this chunk in bytes.
    pub length: u32,
    /// xxh128 hash of the chunk content.
    pub hash: [u8; 16],
}

impl Chunk {
    /// Byte range of this chunk within the source file.
    #[inline]
    pub fn range(&self) -> Range<u64> {
        self.offset..self.offset + self.length as u64
    }
}

/// FastCDC content-defined chunker.
///
/// Processes an entire buffer sequentially, producing chunks with
/// content-defined boundaries.
pub struct Chunker {
    /// Total file size in bytes.
    file_size: u64,
    /// Target chunk size in bytes.
    target_size: u64,
    /// Minimum chunk size (= target_size / 2).
    min_size: u64,
    /// Maximum chunk size (= target_size * 2).
    pub max_size: u64,
    /// Gear table for the rolling hash.
    gear: [u64; 256],
    /// Mask for minimum-size boundary detection.
    mask_min: u64,
    /// Mask for target-size boundary detection.
    mask_target: u64,
}

impl Chunker {
    /// Pre-computed gear table (256 random u64 values).
    ///
    /// Generated from splitmix64(42) — deterministic across all
    /// invocations for reproducible chunk boundaries.
    const GEAR_TABLE: [u64; 256] = {
        let mut table = [0u64; 256];
        let mut i = 0;
        let mut state: u64 = 42;
        while i < 256 {
            state = splitmix64(state);
            table[i] = state;
            i += 1;
        }
        table
    };

    /// Create a new chunker for a file of the given size.
    ///
    /// `target` is the desired chunk size. The actual chunk size will
    /// vary between `target/2` and `target×2`.
    #[must_use]
    pub fn new(file_size: u64, target: u64) -> Self {
        let min = target / 2;
        let max = target * 2;

        // Number of bits for the target chunk size (rounded up).
        let bits = 64 - target.leading_zeros();
        let mask_min = (1u64 << (bits.saturating_sub(1))) - 1;
        let mask_target = (1u64 << bits) - 1;

        Self {
            file_size,
            target_size: target,
            min_size: min.max(1),
            max_size: max.max(min * 2),
            gear: Self::GEAR_TABLE,
            mask_min,
            mask_target,
        }
    }

    /// Create a chunker with adaptive target size based on file size.
    ///
    /// | File size     | Target chunk |
    /// |---------------|-------------|
    /// | ≤ 16 MiB     | 16 KiB      |
    /// | 16 MiB–1 GiB | 64 KiB      |
    /// | 1 GiB–16 GiB | 256 KiB     |
    /// | > 16 GiB     | 1 MiB       |
    #[must_use]
    pub fn adaptive(file_size: u64) -> Self {
        let target = if file_size <= 16 * 1024 * 1024 {
            16 * 1024 // 16 KiB
        } else if file_size <= 1024 * 1024 * 1024 {
            64 * 1024 // 64 KiB
        } else if file_size <= 16 * 1024 * 1024 * 1024 {
            256 * 1024 // 256 KiB
        } else {
            1024 * 1024 // 1 MiB
        };
        Self::new(file_size, target)
    }

    /// Reset the chunker for a new file of the given size.
    pub fn reset(&mut self, file_size: u64) {
        self.file_size = file_size;
    }

    /// Chunk the entire data buffer and return all chunks.
    ///
    /// This is a convenience wrapper around `next_chunk`.
    pub fn chunk_all(&self, data: &[u8]) -> Vec<Chunk> {
        let mut chunks = Vec::new();
        let mut pos: u64 = 0;
        let data_len = data.len() as u64;

        while pos < data_len {
            let remaining = data_len - pos;
            let chunk_len = self.find_boundary(data, pos, remaining);

            let chunk = Chunk {
                offset: pos,
                length: chunk_len as u32,
                hash: [0; 16], // hash to be filled by caller
            };
            chunks.push(chunk);
            pos += chunk_len;
        }

        chunks
    }

    /// Find the next content-defined chunk boundary starting at `pos`.
    ///
    /// Returns the length of the chunk (distance to boundary).
    pub fn find_boundary(&self, data: &[u8], pos: u64, remaining: u64) -> u64 {
        // If remaining data is less than or equal to max_size, return all of it.
        if remaining <= self.min_size {
            return remaining;
        }

        let mut hash: u64 = 0;
        let end = data.len().min((pos + self.max_size) as usize);
        let start = pos as usize;

        // Phase 1: from min_size to target_size, use strict mask (mask_min)
        let target_end = (start + self.target_size as usize).min(end);
        for i in start + self.min_size as usize..target_end {
            hash = (hash << 1).wrapping_add(self.gear[data[i] as usize]);
            if hash & self.mask_min == 0 {
                return (i - start) as u64;
            }
        }

        // Phase 2: from target_size to max_size, use relaxed mask (mask_target)
        for i in target_end..end {
            hash = (hash << 1).wrapping_add(self.gear[data[i] as usize]);
            if hash & self.mask_target == 0 {
                return (i - start) as u64;
            }
        }

        // Phase 3: max_size reached — force split
        self.max_size.min(remaining)
    }
}

/// Splitmix64 PRNG — deterministic, used only at compile time.
const fn splitmix64(mut state: u64) -> u64 {
    state = state.wrapping_add(0x9e3779b97f4a7c15u64);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9u64);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111ebu64);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunker_deterministic() {
        let data = b"Hello, World! This is a test of the FastCDC chunker. "
            .repeat(100);
        let chunker = Chunker::adaptive(data.len() as u64);
        let chunks1 = chunker.chunk_all(&data);
        let chunks2 = chunker.chunk_all(&data);
        assert_eq!(chunks1.len(), chunks2.len());
        for (c1, c2) in chunks1.iter().zip(chunks2.iter()) {
            assert_eq!(c1.offset, c2.offset);
            assert_eq!(c1.length, c2.length);
        }
    }

    #[test]
    fn test_chunker_reconstructs() {
        let data = b"abcdefghijklmnopqrstuvwxyz".repeat(500);
        let chunker = Chunker::new(data.len() as u64, 128);
        let chunks = chunker.chunk_all(&data);
        let mut reconstructed = Vec::new();
        for c in &chunks {
            let start = c.offset as usize;
            let end = start + c.length as usize;
            reconstructed.extend_from_slice(&data[start..end]);
        }
        assert_eq!(reconstructed, data);
    }

    #[test]
    fn test_chunker_size_bounds() {
        let data = vec![b'a'; 100_000];
        let chunker = Chunker::new(data.len() as u64, 1024);
        let chunks = chunker.chunk_all(&data);
        for c in &chunks {
            assert!(
                c.length >= 512,
                "chunk too small: {} < 512",
                c.length
            );
            assert!(
                c.length <= 2048,
                "chunk too large: {} > 2048",
                c.length
            );
        }
    }

    #[test]
    fn test_chunker_all_data_accounted() {
        let data = vec![b'x'; 50_000];
        let chunker = Chunker::new(data.len() as u64, 1024);
        let chunks = chunker.chunk_all(&data);
        let total: u64 = chunks.iter().map(|c| c.length as u64).sum();
        assert_eq!(total, data.len() as u64);
    }
}
