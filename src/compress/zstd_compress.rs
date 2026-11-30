//! Zstandard compression.
//!
//! Zstd provides the best compression ratio among the supported
//! algorithms with good speed. Default level is 3 (recommended
//! trade-off between ratio and speed).

use super::{CompressionAlgo, Compressor};

/// Zstandard compressor.
pub struct ZstdCompressor {
    level: i32,
}

impl ZstdCompressor {
    /// Create a new zstd compressor with the given level (1-19).
    #[must_use]
    pub fn new(level: u8) -> Self {
        Self {
            level: level as i32,
        }
    }
}

impl Compressor for ZstdCompressor {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        // Level 0 = default (3). Use the level directly.
        zstd::encode_all(std::io::Cursor::new(data), self.level)
            .expect("zstd compression failed")
    }

    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>> {
        zstd::decode_all(std::io::Cursor::new(data)).ok()
    }

    fn algo(&self) -> CompressionAlgo {
        CompressionAlgo::Zstd
    }
}
