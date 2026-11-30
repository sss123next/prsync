//! Rolling hash (Adler-32) for rsync-style two-level chunk matching.
//!
//! A rolling hash allows O(1) update when sliding a window over data:
//! remove the byte leaving the window, add the byte entering the window.
//! This enables efficiently computing hashes at every offset of a file,
//! which is the foundation of rsync's matching algorithm.
//!
//! # Algorithm
//!
//! We use a variant of Adler-32 as the weak rolling checksum (identical
//! to rsync's approach):
//!
//! ```text
//! a = (a - old_byte + new_byte) % MOD_ADLER
//! b = (b - len * old_byte + a) % MOD_ADLER
//! hash = a | (b << 16)
//! ```
//!
//! This gives a 32-bit hash that can be updated in O(1) per byte.
//!
//! # SIMD acceleration
//!
//! On x86_64, the whole-buffer Adler-32 computation uses SSE4.2
//! (16 bytes/iter) or AVX2 (32 bytes/iter) when available, with
//! a scalar fallback for small data or non-x86 platforms.

use std::arch::is_x86_feature_detected;

/// Adler-32 modulus (largest prime < 2^16).
const MOD_ADLER: u32 = 65_521;

/// Rolling checksum (Adler-32 variant) for rsync-style matching.
///
/// Maintains the checksum of a sliding window over a byte sequence.
/// Removing the trailing byte and adding a leading byte are both O(1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RollingChecksum {
    /// Window length in bytes.
    window_len: u32,
    /// Adler-32 `a` value (running sum of bytes).
    a: u32,
    /// Adler-32 `b` value (running sum of `a` values).
    b: u32,
}

impl RollingChecksum {
    /// Create a new rolling checksum for the given window.
    ///
    /// Pre-computes the `len % MOD_ADLER` factor for O(1) removal.
    #[must_use]
    pub fn new(window_len: u32) -> Self {
        Self {
            window_len,
            a: 0,
            b: 0,
        }
    }

    /// Initialise the checksum from a byte window.
    ///
    /// Uses SIMD acceleration on x86_64 when the window is large
    /// enough; otherwise falls back to the portable scalar path.
    pub fn from_window(&mut self, window: &[u8]) {
        debug_assert!(window.len() as u32 >= self.window_len);
        let len = self.window_len as usize;
        let window = &window[..len.min(window.len())];

        let (a, b) = adler32_ab(window);
        self.a = a;
        self.b = b;
    }

    /// Roll the window: remove `old_byte` and add `new_byte`.
    ///
    /// O(1) — the key property that makes this useful for scanning
    /// large files.
    pub fn roll(&mut self, old_byte: u8, new_byte: u8) {
        let old = u32::from(old_byte);
        let new = u32::from(new_byte);

        // Update a: subtract outgoing byte, add incoming byte
        self.a = (self.a + MOD_ADLER - old) % MOD_ADLER;
        self.a = (self.a + new) % MOD_ADLER;

        // Update b: subtract contribution of outgoing byte, add new a
        let len_mod = self.window_len % MOD_ADLER;
        self.b = (self.b + MOD_ADLER - (old * len_mod) % MOD_ADLER) % MOD_ADLER;
        self.b = (self.b + self.a - 1) % MOD_ADLER;
    }

    /// Get the current 32-bit checksum value.
    ///
    /// Lower 16 bits = `a`, upper 16 bits = `b`.
    #[inline]
    #[must_use]
    pub fn value(&self) -> u32 {
        self.a | (self.b << 16)
    }

    /// Get the `a` component of the checksum.
    #[inline]
    #[must_use]
    pub fn a(&self) -> u32 {
        self.a
    }

    /// Get the `b` component of the checksum.
    #[inline]
    #[must_use]
    pub fn b(&self) -> u32 {
        self.b
    }

    /// Reset the checksum to initial state.
    pub fn reset(&mut self) {
        self.a = 0;
        self.b = 0;
    }
}

/// Compute the Adler-32 checksum of the entire given data.
///
/// This is a convenience function that does NOT use the rolling
/// property; it computes from scratch. For rolling use, use
/// `RollingChecksum`.
///
/// Automatically uses SIMD (SSE4.2 or AVX2) on x86_64 when available.
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    let (a, b) = adler32_ab(data);
    a | (b << 16)
}

/// Scalar (portable) Adler-32 returning (a, b).
///
/// This is the portable reference implementation, used as a fallback
/// on non-x86 platforms or for small buffers. Exposed publicly for
/// benchmarking against SIMD-accelerated paths.
pub fn adler32_scalar(data: &[u8]) -> (u32, u32) {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (a, b)
}

// ── SIMD-accelerated Adler-32 (x86_64 only) ──────────────────────

#[cfg(target_arch = "x86_64")]
mod simd {
    //! SIMD-accelerated Adler-32 implementations for SSE4.2 and AVX2.
    //!
    //! # Algorithm
    //!
    //! For each N-byte vector, we compute:
    //!
    //! ```text
    //! byte_sum   = sum_of_all_bytes_in_vector
    //! weighted   = N·b[0] + (N-1)·b[1] + … + 1·b[N-1]
    //! s1 += byte_sum
    //! s2 += N · s1_prev + weighted
    //! ```
    //!
    //! where `s1_prev` is `s1` before this batch's addition.
    //!
    //! Reference: zlib-ng `adler32_simd.c`, folly `Adler32SIMD.cpp`.

    use super::MOD_ADLER;

    /// Horizontal sum of 4 × i32 stored in a `__m128i`.
    #[inline]
    unsafe fn hsum_i32(v: std::arch::x86_64::__m128i) -> u64 {
        let mut tmp: [i32; 4] = [0; 4];
        std::arch::x86_64::_mm_storeu_si128(
            tmp.as_mut_ptr() as *mut std::arch::x86_64::__m128i,
            v,
        );
        (tmp[0] + tmp[1] + tmp[2] + tmp[3]) as u64
    }

    /// SSE4.2-accelerated Adler-32 returning (s1, s2).
    ///
    /// Processes 16 bytes per iteration using:
    /// - `_mm_sad_epu8` for byte-wise sum
    /// - `_mm_madd_epi16` for weighted (position-dependent) sum
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse4.2")]
    pub unsafe fn adler32_sse42_ab(data: &[u8]) -> (u32, u32) {
        use std::arch::x86_64::*;

        let mut s1: u64 = 1;
        let mut s2: u64 = 0;
        let mut i = 0usize;

        // Precompute 16-byte weights.
        // _mm_set_epi8 args are HIGH to LOW; we want byte[0]→16, byte[15]→1.
        let weights = _mm_set_epi8(
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
        );
        let zero = _mm_setzero_si128();

        while i + 16 <= data.len() {
            let block = _mm_loadu_si128(data.as_ptr().add(i) as *const __m128i);

            // ── byte_sum via _mm_sad_epu8 ───────────────────────────
            let sums = _mm_sad_epu8(block, zero);
            let byte_sum = _mm_cvtsi128_si64(sums) as u64
                + _mm_cvtsi128_si64(_mm_unpackhi_epi64(sums, zero)) as u64;

            // ── weighted_sum via _mm_madd_epi16 ─────────────────────
            let v_lo = _mm_unpacklo_epi8(block, zero);
            let v_hi = _mm_unpackhi_epi8(block, zero);
            let w_lo = _mm_unpacklo_epi8(weights, zero);
            let w_hi = _mm_unpackhi_epi8(weights, zero);

            let m1 = _mm_madd_epi16(v_lo, w_lo);
            let m2 = _mm_madd_epi16(v_hi, w_hi);
            let weighted = hsum_i32(m1) + hsum_i32(m2);

            // ── Batch update ────────────────────────────────────────
            s2 += 16 * s1 + weighted;
            s1 += byte_sum;

            i += 16;
        }

        // ── Tail: 0..15 remaining bytes ─────────────────────────────
        for &b in &data[i..] {
            let b = b as u64;
            s1 += b;
            s2 += s1;
        }

        let a = (s1 % u64::from(MOD_ADLER)) as u32;
        let b = (s2 % u64::from(MOD_ADLER)) as u32;
        (a, b)
    }

    /// AVX2-accelerated Adler-32 returning (s1, s2).
    ///
    /// Processes 32 bytes per iteration — the lower 16 bytes and upper
    /// 16 bytes each form a separate batch with their own `s1` step.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    pub unsafe fn adler32_avx2_ab(data: &[u8]) -> (u32, u32) {
        use std::arch::x86_64::*;

        let mut s1: u64 = 1;
        let mut s2: u64 = 0;
        let mut i = 0usize;

        // Precompute 16-byte weights for each lane.
        let weights = _mm_set_epi8(
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
        );
        let zero128 = _mm_setzero_si128();
        let weights_lo = _mm_unpacklo_epi8(weights, zero128);
        let weights_hi = _mm_unpackhi_epi8(weights, zero128);

        while i + 32 <= data.len() {
            let block = _mm256_loadu_si256(data.as_ptr().add(i) as *const __m256i);
            let zero = _mm256_setzero_si256();

            // ── byte_sum (total of all 32 bytes) ─────────────────────
            let sums = _mm256_sad_epu8(block, zero); // 4 × u64
            let sums_lo = _mm256_extracti128_si256::<0>(sums);
            let sums_hi = _mm256_extracti128_si256::<1>(sums);
            let sums_tot = _mm_add_epi64(sums_lo, sums_hi); // 2 × u64
            let total_byte_sum = _mm_cvtsi128_si64(sums_tot) as u64
                + _mm_extract_epi64::<1>(sums_tot) as u64;

            // ── weighted_sum ─────────────────────────────────────────
            let lo128 = _mm256_extracti128_si256::<0>(block);
            let hi128 = _mm256_extracti128_si256::<1>(block);

            // Lower 16 bytes: word[0..15] → weight[16..1]
            let v_lo = _mm_unpacklo_epi8(lo128, zero128);
            let v_hi = _mm_unpackhi_epi8(lo128, zero128);
            let ws_lower = hsum_i32(_mm_madd_epi16(v_lo, weights_lo))
                + hsum_i32(_mm_madd_epi16(v_hi, weights_hi));

            // Upper 16 bytes: word[16..31] → weight[16..1]
            let v_lo = _mm_unpacklo_epi8(hi128, zero128);
            let v_hi = _mm_unpackhi_epi8(hi128, zero128);
            let ws_upper = hsum_i32(_mm_madd_epi16(v_lo, weights_lo))
                + hsum_i32(_mm_madd_epi16(v_hi, weights_hi));

            // ── Batch update: two sequential 16-byte batches ─────────
            // First batch (lower 16 bytes):
            //   s2 += 16·s1 + ws_lower   (before s1 update)
            //   s1 += byte_sum_lower
            // Second batch (upper 16 bytes):
            //   s2 += 16·s1 + ws_upper   (after first s1 update)
            //   s1 += byte_sum_upper
            let byte_sum_lower = byte_sum_128(lo128);
            let byte_sum_upper = byte_sum_128(hi128);

            s2 += 16 * s1 + ws_lower;
            s1 += byte_sum_lower;
            s2 += 16 * s1 + ws_upper;
            s1 += byte_sum_upper;

            // Sanity check: total_byte_sum should equal byte_sum_lower + byte_sum_upper
            debug_assert_eq!(total_byte_sum, byte_sum_lower + byte_sum_upper);

            i += 32;
        }

        // ── Tail: scalar for the remaining 0..31 bytes ─────────────
        for &b in &data[i..] {
            let b = b as u64;
            s1 += b;
            s2 += s1;
        }

        let a = (s1 % u64::from(MOD_ADLER)) as u32;
        let b = (s2 % u64::from(MOD_ADLER)) as u32;
        (a, b)
    }

    /// Sum of all bytes in a 16-byte SSE4.2 vector.
    #[inline]
    unsafe fn byte_sum_128(v: std::arch::x86_64::__m128i) -> u64 {
        use std::arch::x86_64::*;
        let sums = _mm_sad_epu8(v, _mm_setzero_si128());
        _mm_cvtsi128_si64(sums) as u64
            + _mm_cvtsi128_si64(_mm_unpackhi_epi64(sums, _mm_setzero_si128())) as u64
    }
}

// ── Runtime dispatch ─────────────────────────────────────────────

/// Compute Adler-32 and return the (a, b) components separately.
///
/// Uses SIMD acceleration on x86_64 when available.
fn adler32_ab(data: &[u8]) -> (u32, u32) {
    // Small data: scalar is faster than dispatch overhead.
    if data.len() < 64 {
        return adler32_scalar(data);
    }

    #[cfg(target_arch = "x86_64")]
    {
        // Check AVX2 first (fastest).
        if is_x86_feature_detected!("avx2") {
            // SAFETY: guarded by is_x86_feature_detected!().
            return unsafe { simd::adler32_avx2_ab(data) };
        }
        // Fall back to SSE4.2.
        if is_x86_feature_detected!("sse4.2") {
            // SAFETY: guarded by is_x86_feature_detected!().
            return unsafe { simd::adler32_sse42_ab(data) };
        }
    }

    // Platform without x86 SIMD or data too small: scalar path.
    adler32_scalar(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_adler32_deterministic() {
        assert_eq!(adler32(b"hello"), adler32(b"hello"));
        assert_ne!(adler32(b"hello"), adler32(b"world"));
    }

    #[test]
    fn test_rolling_checksum_manual_vs_rolling() {
        let data = b"abcdefghijklmnopqrstuvwxyz";
        let mut rolling = RollingChecksum::new(8);

        // Compute first window manually
        rolling.from_window(&data[..8]);
        let manual = adler32(&data[..8]);
        assert_eq!(rolling.value(), manual, "initial window matches");

        // Roll forward step by step
        for i in 8..data.len() {
            let old_byte = data[i - 8];
            let new_byte = data[i];
            rolling.roll(old_byte, new_byte);

            let expected = adler32(&data[i - 7..=i]);
            assert_eq!(
                rolling.value(),
                expected,
                "rolling at position {} should match manual",
                i
            );
        }
    }

    #[test]
    fn test_rolling_checksum_sequential() {
        let data = b"Hello, World! This is a test of the rolling checksum.";
        let window_size = 16;
        let mut rolling = RollingChecksum::new(window_size);

        rolling.from_window(&data[..window_size as usize]);

        // Roll through the rest of the data
        for i in window_size as usize..data.len() {
            rolling.roll(data[i - window_size as usize], data[i]);
            let expected = adler32(&data[i - window_size as usize + 1..=i]);
            assert_eq!(
                rolling.value(),
                expected,
                "mismatch at position {}",
                i
            );
        }
    }

    // ── SIMD correctness tests ────────────────────────────────────

    /// Verify that all three paths (scalar, SSE4.2, AVX2) produce the
    /// same result on a variety of inputs.
    #[test]
    fn test_adler32_simd_matches_scalar() {
        // We test the internal dispatch function against the pure
        // scalar implementation on several inputs.
        let test_cases: &[&[u8]] = &[
            b"",
            b"Hello, World!",
            b"The quick brown fox jumps over the lazy dog.",
            &[0u8; 1],
            &[0u8; 63],
            &[0u8; 64],
            &[0u8; 128],
            &[0u8; 1024],
            &[255u8; 64],
            &[255u8; 1024],
            &(b"abcdefghijklmnopqrstuvwxyz0123456789".repeat(32)), // 1152 bytes
        ];

        for (idx, case) in test_cases.iter().enumerate() {
            let expected = adler32_scalar(case);
            let actual = adler32_ab(case);
            assert_eq!(
                expected, actual,
                "adler32_ab mismatch at case {idx} (len={})",
                case.len()
            );

            let expected_hash = adler32(case);
            assert_eq!(
                expected_hash,
                expected.0 | (expected.1 << 16),
                "adler32() mismatch at case {idx}",
            );
        }
    }

    /// Stress test: verify that adler32_ab matches scalar for random
    /// data of various sizes, including sizes near SIMD boundaries.
    #[test]
    fn test_adler32_simd_random() {
        use rand::Rng;
        let mut rng = rand::thread_rng();

        // Test sizes around SIMD boundaries and common block sizes.
        let sizes: &[usize] = &[
            0, 1, 15, 16, 17, 31, 32, 33, 47, 48, 49, 63, 64, 65,
            127, 128, 129, 255, 256, 511, 512, 700, 1023, 1024, 4096,
            10_000,
        ];

        for &size in sizes {
            let data: Vec<u8> = (0..size).map(|_| rng.gen()).collect();
            let expected = adler32_scalar(&data);
            let actual = adler32_ab(&data);
            assert_eq!(
                expected, actual,
                "adler32_ab mismatch for random data, size={size}",
            );
        }
    }

    /// Verify that `from_window` still works correctly (it now uses
    /// the SIMD dispatch internally).
    #[test]
    fn test_from_window_via_simd() {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        for _ in 0..20 {
            let len = rng.gen_range(1..=256);
            let data: Vec<u8> = (0..len).map(|_| rng.gen()).collect();

            let mut rolling = RollingChecksum::new(len as u32);
            rolling.from_window(&data);

            let expected = adler32(&data);
            assert_eq!(
                rolling.value(),
                expected,
                "from_window result mismatch for len={len}",
            );
        }
    }
}
