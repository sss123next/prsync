//! Compression algorithms for transfer.
//!
//! Provides zstd and lz4 compression with a common `Compressor`
//! trait. Used by the transfer pipeline when `--compress` is set.
//!
//! # Integration
//!
//! The compressor sits between the pipeline and the wire:
//!
//! ```text
//! chunk → hash → [compress → send] → wire → [receive → decompress] → write
//! ```

pub mod lz4_compress;
pub mod zstd_compress;

use std::fmt;

/// Supported compression algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum CompressionAlgo {
    /// Zstandard — best compression ratio, fast (default).
    Zstd,
    /// LZ4 — fastest compression/decompression, lower ratio.
    Lz4,
}

impl CompressionAlgo {
    /// Parse from a string (cli argument).
    ///
    /// Named `from_name`, not `from_str`, so it cannot be mistaken for
    /// [`std::str::FromStr::from_str`], whose signature it does not have.
    #[must_use]
    pub fn from_name(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "zstd" | "zstandard" => Some(Self::Zstd),
            "lz4" => Some(Self::Lz4),
            _ => None,
        }
    }
}

impl fmt::Display for CompressionAlgo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zstd => write!(f, "zstd"),
            Self::Lz4 => write!(f, "lz4"),
        }
    }
}

/// Compression level range per algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionLevel {
    pub algo: CompressionAlgo,
    /// Raw level (1-19 for zstd, 1-12 for lz4).
    pub level: u8,
}

impl CompressionLevel {
    /// Clamp the level to valid range for the algorithm.
    #[must_use]
    pub fn clamp(algo: CompressionAlgo, level: u8) -> Self {
        let max = match algo {
            CompressionAlgo::Zstd => 19,
            CompressionAlgo::Lz4 => 12,
        };
        Self {
            algo,
            level: level.max(1).min(max),
        }
    }
}

/// Trait for compression algorithms.
pub trait Compressor: Send + Sync {
    /// Compress `data` and return the compressed bytes.
    fn compress(&self, data: &[u8]) -> Vec<u8>;

    /// Decompress `data` and return the original bytes.
    /// Returns `None` if decompression fails.
    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>>;

    /// The algorithm used by this compressor.
    fn algo(&self) -> CompressionAlgo;
}

/// Create a compressor for the given algorithm and level.
#[must_use]
pub fn create_compressor(algo: CompressionAlgo, level: CompressionLevel) -> Box<dyn Compressor> {
    match algo {
        CompressionAlgo::Zstd => Box::new(zstd_compress::ZstdCompressor::new(level.level)),
        CompressionAlgo::Lz4 => Box::new(lz4_compress::Lz4Compressor::new(level.level)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compression_algo_from_str() {
        assert_eq!(
            CompressionAlgo::from_name("zstd"),
            Some(CompressionAlgo::Zstd)
        );
        assert_eq!(
            CompressionAlgo::from_name("ZSTD"),
            Some(CompressionAlgo::Zstd)
        );
        assert_eq!(
            CompressionAlgo::from_name("lz4"),
            Some(CompressionAlgo::Lz4)
        );
        assert_eq!(CompressionAlgo::from_name("unknown"), None);
    }

    #[test]
    fn test_compression_level_clamp() {
        let z = CompressionLevel::clamp(CompressionAlgo::Zstd, 1);
        assert_eq!(z.level, 1);
        let z = CompressionLevel::clamp(CompressionAlgo::Zstd, 99);
        assert_eq!(z.level, 19);
        let z = CompressionLevel::clamp(CompressionAlgo::Zstd, 0);
        assert_eq!(z.level, 1);
    }

    #[test]
    fn test_zstd_roundtrip() {
        let compressor = create_compressor(
            CompressionAlgo::Zstd,
            CompressionLevel::clamp(CompressionAlgo::Zstd, 3),
        );
        let data = b"Hello, World! This is a test of zstd compression. \
                     Hello, World! This is a test of zstd compression. \
                     Hello, World! This is a test of zstd compression. \
                     Hello, World! This is a test of zstd compression.";
        let compressed = compressor.compress(data);
        assert!(
            compressed.len() < data.len(),
            "compressed {} >= original {}",
            compressed.len(),
            data.len()
        );
        let decompressed = compressor.decompress(&compressed).unwrap();
        assert_eq!(decompressed, data);
    }

    #[test]
    fn test_lz4_roundtrip() {
        let compressor = create_compressor(
            CompressionAlgo::Lz4,
            CompressionLevel::clamp(CompressionAlgo::Lz4, 1),
        );
        let data = b"Hello, World! This is a test of lz4 compression.";
        let compressed = compressor.compress(data);
        let decompressed = compressor.decompress(&compressed).unwrap();
        assert_eq!(decompressed, data);
    }
}
