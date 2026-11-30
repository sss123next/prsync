//! BLAKE3 hash implementation.
//!
//! BLAKE3 is a cryptographic hash with SIMD acceleration built in
//! (SSE4.1, AVX2, AVX-512, NEON). The `blake3` crate performs
//! runtime CPU feature detection and selects the optimal inner loop.
//!
//! # Performance
//!
//! | SIMD level | Throughput (approx.) |
//! |------------|---------------------|
//! | AVX-512    | ~12 GB/s           |
//! | AVX2       | ~8 GB/s            |
//! | SSE4.1     | ~5 GB/s            |
//! | Portable   | ~1.5 GB/s          |
//!
//! BLAKE3 is slower than xxh128 for the same SIMD level (~7.5 GB/s
//! for xxh128 AVX2 vs ~8 GB/s for BLAKE3 AVX2 — they're competitive),
//! but provides cryptographic strength (256-bit output, resistance to
//! length extension, etc.).
//!
//! We truncate BLAKE3's 256-bit output to 128 bits (16 bytes) for
//! uniform chunk hash size matching xxh128.

/// Compute a truncated BLAKE3 hash of the input data.
///
/// Returns the first 16 bytes (128 bits) of the 256-bit BLAKE3 hash.
/// This matches the chunk hash size used by xxh128 (128 bits).
#[inline]
pub fn blake3_128(data: &[u8]) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(data);
    let hash = hasher.finalize();
    let bytes = hash.as_bytes();
    let mut result = [0u8; 16];
    result.copy_from_slice(&bytes[..16]);
    result
}

/// Compute a full 256-bit BLAKE3 hash.
#[inline]
pub fn blake3_256(data: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(data);
    *hasher.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_blake3_deterministic() {
        assert_eq!(blake3_128(b"hello"), blake3_128(b"hello"));
        assert_ne!(blake3_128(b"hello"), blake3_128(b"world"));
    }

    #[test]
    fn test_blake3_empty() {
        let hash = blake3_128(b"");
        assert_ne!(hash, [0u8; 16]); // Not all zeros
    }

    #[test]
    fn test_blake3_length() {
        let hash = blake3_128(b"test data");
        assert_eq!(hash.len(), 16);
    }

    #[test]
    fn test_blake3_256_length() {
        let hash = blake3_256(b"test data");
        assert_eq!(hash.len(), 32);
    }

    #[test]
    fn test_blake3_known_value() {
        // BLAKE3 test vector from the spec (empty input)
        // Verified against b3sum 1.8.8 (crate version in use)
        let hash = blake3_256(b"");
        let expected = [
            0xaf, 0x13, 0x49, 0xb9, 0xf5, 0xf9, 0xa1, 0xa6,
            0xa0, 0x40, 0x4d, 0xea, 0x36, 0xdc, 0xc9, 0x49,
            0x9b, 0xcb, 0x25, 0xc9, 0xad, 0xc1, 0x12, 0xb7,
            0xcc, 0x9a, 0x93, 0xca, 0xe4, 0x1f, 0x32, 0x62,
        ];
        assert_eq!(hash, expected);
    }

    #[test]
    fn test_blake3_128_truncation() {
        // Verify blake3_128 == first 16 bytes of blake3_256
        let full = blake3_256(b"some data");
        let truncated = blake3_128(b"some data");
        assert_eq!(truncated, full[..16]);
    }
}
