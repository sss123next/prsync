//! xxh128 (XXH3-128) hash implementation.
//!
//! Wraps `xxhash-rust` crate with the XXH3 feature for the fastest
//! non-cryptographic hashing on modern x86-64.
//!
//! # Performance
//!
//! | SIMD level | Throughput (approx.) |
//! |------------|---------------------|
//! | AVX2       | ~59 GB/s           |
//! | SSE4.2     | ~35 GB/s           |
//! | Portable   | ~15 GB/s           |
//!
//! Runtime SIMD dispatch is handled by `xxhash-rust` compile-time
//! via `-C target-cpu=native`. Future: explicit dispatch via `raw-cpuid`.

use xxhash_rust::xxh3;

/// Compute xxh128 hash of the input data.
///
/// Uses the one-shot API which is faster than streaming for
/// whole-buffer hashing (our primary use case).
#[inline]
pub fn xxh128(data: &[u8]) -> [u8; 16] {
    xxh3::xxh3_128(data).to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xxh128_deterministic() {
        let data = b"hello world";
        assert_eq!(xxh128(data), xxh128(data));
    }

    #[test]
    fn test_xxh128_different_inputs() {
        assert_ne!(xxh128(b"foo"), xxh128(b"bar"));
    }

    #[test]
    fn test_xxh128_empty() {
        // xxh128 of empty input is well-defined (not a panic)
        let h = xxh128(b"");
        assert_ne!(h, [0; 16]);
    }
}
