//! Hashing algorithms and SIMD dispatch.
//!
//! Default algorithm: xxh128 (XXH3-128) — fastest non-cryptographic hash
//! on modern x86-64 with AVX2. Falls back to portable implementation
//! when AVX2/SSE4.2 are unavailable.

pub mod rolling;
pub mod xxhash;

/// Supported hash algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        HashAlgo::Blake3 => xxhash::xxh128(data), // FIXME: replace with blake3 once added
    }
}

/// Hash the given data using the default algorithm (xxh128).
#[inline]
pub fn hash_default(data: &[u8]) -> [u8; 16] {
    xxhash::xxh128(data)
}
