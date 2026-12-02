//! LZ4 compression.
//!
//! LZ4 prioritises speed over ratio — it is the fastest compression
//! algorithm, suitable for scenarios where CPU is the bottleneck.
//! Level is accepted but lz4_flex 0.11 always uses the fast default.

use super::{CompressionAlgo, Compressor};

/// LZ4 compressor using `lz4_flex`.
pub struct Lz4Compressor {
    #[allow(dead_code)]
    level: u8,
}

impl Lz4Compressor {
    /// Create a new LZ4 compressor with the given level (1-12).
    #[must_use]
    pub fn new(level: u8) -> Self {
        Self { level }
    }
}

impl Compressor for Lz4Compressor {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        // lz4_flex::compress_prepend_size includes the original size
        // in the output for safe decompression.
        lz4_flex::compress_prepend_size(data)
    }

    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>> {
        // Try prepend-size format first (more common)
        lz4_flex::decompress_size_prepended(data).ok()
            .or_else(|| {
                // Fall back to raw frame decompression
                lz4_flex::block::decompress(data, data.len().checked_mul(4)?).ok()
            })
    }

    fn algo(&self) -> CompressionAlgo {
        CompressionAlgo::Lz4
    }
}
