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
    /// Complexity: O(window_len). Used at the start of a scan.
    pub fn from_window(&mut self, window: &[u8]) {
        debug_assert!(window.len() as u32 >= self.window_len);
        let len = self.window_len as usize;
        let window = &window[..len.min(window.len())];

        self.a = 1;
        self.b = 0;
        for &byte in window {
            self.a = (self.a + u32::from(byte)) % MOD_ADLER;
            self.b = (self.b + self.a) % MOD_ADLER;
        }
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
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    a | (b << 16)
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
}
