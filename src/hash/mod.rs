//! Hashing algorithms and SIMD dispatch.
//!
//! Default algorithm: xxh128 (XXH3-128) — fastest non-cryptographic hash
//! on modern x86-64 with AVX2. Falls back to portable implementation
//! when AVX2/SSE4.2 are unavailable.

pub mod blake3_hash;
pub mod rolling;
pub mod simd_detect;
pub mod xxhash;

use rayon::prelude::*;

use crate::scan::chunker::Chunk;

/// Supported hash algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum HashAlgo {
    /// xxh128 (XXH3-128) — default, fastest
    Xxh128,
    /// BLAKE3 — cryptographic, portable
    Blake3,
}

/// Hash the given data using the selected algorithm.
///
/// Returns a 128-bit (16-byte) hash for both algorithms; BLAKE3 is
/// truncated to 128 bits for uniform chunk hash size.
#[inline]
pub fn hash(algo: HashAlgo, data: &[u8]) -> [u8; 16] {
    match algo {
        HashAlgo::Xxh128 => xxhash::xxh128(data),
        HashAlgo::Blake3 => blake3_hash::blake3_128(data),
    }
}

/// Hash the given data using the default algorithm (xxh128).
#[inline]
pub fn hash_default(data: &[u8]) -> [u8; 16] {
    xxhash::xxh128(data)
}

/// Hash many chunks in parallel using rayon.
///
/// Each chunk's `.hash` field is filled from its content in the source
/// data buffer. This is embarrassingly parallel — each chunk is hashed
/// independently.
///
/// # Panics
///
/// Panics if any chunk's offset+length exceeds the data buffer.
pub fn hash_chunks_parallel(chunks: &mut [Chunk], data: &[u8]) {
    chunks.par_iter_mut().for_each(|chunk| {
        let start = chunk.offset as usize;
        let end = start + chunk.length as usize;
        chunk.hash = hash_default(&data[start..end]);
    });
}
