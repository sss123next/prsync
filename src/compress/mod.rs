//! Compression algorithms for transfer.
//!
//! Provides zstd, lz4, and zlib (deflate) compression with a common
//! `Compressor` trait. Used by the transfer pipeline when `--compress`
//! is set.
//!
//! # Integration
//!
//! The compressor sits between the pipeline and the wire:
//!
//! ```text
//! chunk → hash → [compress → send] → wire → [receive → decompress] → write
//! ```

pub mod lz4_compress;
pub mod zlib_compat;
pub mod zstd_compress;

use std::fmt;

/// Supported compression algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionAlgo {
    /// Zstandard — best compression ratio, fast (default).
    Zstd,
    /// LZ4 — fastest compression/decompression, lower ratio.
    Lz4,
    /// Zlib (Deflate) — rsync-compatible.
    Zlib,
}

impl CompressionAlgo {
    /// Parse from a string (cli argument).
    #[must_use]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "zstd" | "zstandard" => Some(Self::Zstd),
            "lz4" => Some(Self::Lz4),
            "zlib" | "deflate" => Some(Self::Zlib),
            _ => None,
        }
    }
}

impl fmt::Display for CompressionAlgo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zstd => write!(f, "zstd"),
            Self::Lz4 => write!(f, "lz4"),
            Self::Zlib => write!(f, "zlib"),
        }
    }
}

/// Compression level range per algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionLevel {
    pub algo: CompressionAlgo,
    /// Raw level (1-19 for zstd, 1-12 for lz4, 1-9 for zlib).
    pub level: u8,
}

impl CompressionLevel {
    /// Clamp the level to valid range for the algorithm.
    #[must_use]
    pub fn clamp(algo: CompressionAlgo, level: u8) -> Self {
        let max = match algo {
            CompressionAlgo::Zstd => 19,
            CompressionAlgo::Lz4 => 12,
            CompressionAlgo::Zlib => 9,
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
        CompressionAlgo::Zlib => Box::new(zlib_compat::ZlibCompressor::new(level.level)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compression_algo_from_str() {
        assert_eq!(CompressionAlgo::from_str("zstd"), Some(CompressionAlgo::Zstd));
        assert_eq!(CompressionAlgo::from_str("ZSTD"), Some(CompressionAlgo::Zstd));
        assert_eq!(CompressionAlgo::from_str("lz4"), Some(CompressionAlgo::Lz4));
        assert_eq!(CompressionAlgo::from_str("zlib"), Some(CompressionAlgo::Zlib));
        assert_eq!(CompressionAlgo::from_str("unknown"), None);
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
        // Use repetitive data that compresses well at zstd level 3
        let data = b"Hello, World! This is a test of zstd compression. Hello, World! This is a test of zstd compression. Hello, World! This is a test of zstd compression. Hello, World! This is a test of zstd compression.";
        let compressed = compressor.compress(data);
        assert!(compressed.len() < data.len(), "compressed length {} >= original {}", compressed.len(), data.len());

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

    #[test]
    fn test_zlib_roundtrip() {
        let compressor = create_compressor(
            CompressionAlgo::Zlib,
            CompressionLevel::clamp(CompressionAlgo::Zlib, 6),
        );
        let data = b"Hello, World! This is a test of zlib compression.";
        let compressed = compressor.compress(data);
        let decompressed = compressor.decompress(&compressed).unwrap();
        assert_eq!(decompressed, data);
    }
}
