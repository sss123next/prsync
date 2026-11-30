//! Zlib (Deflate) compression — rsync-compatible.
//!
//! Uses `flate2` with the `rust_backend` feature for a pure Rust
//! implementation (no C library dependency). Compression levels 1-9,
//! default 6 (matching gzip's default).

use flate2::read::{DeflateDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, ZlibEncoder};
use flate2::Compression;

use std::io::Write;

use super::{CompressionAlgo, Compressor};

/// Zlib/deflate compressor for rsync compatibility.
pub struct ZlibCompressor {
    level: Compression,
    /// Use zlib framing (default) or raw deflate.
    zlib_mode: bool,
}

impl ZlibCompressor {
    /// Create a new zlib compressor with the given level (1-9).
    #[must_use]
    pub fn new(level: u8) -> Self {
        Self {
            level: Compression::new(level as u32),
            zlib_mode: true,
        }
    }

    /// Create a raw deflate compressor (no zlib header).
    #[must_use]
    pub fn new_deflate(level: u8) -> Self {
        Self {
            level: Compression::new(level as u32),
            zlib_mode: false,
        }
    }
}

impl Compressor for ZlibCompressor {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        if self.zlib_mode {
            let mut encoder = ZlibEncoder::new(Vec::new(), self.level);
            encoder.write_all(data).expect("zlib compression write");
            encoder.finish().expect("zlib compression finish")
        } else {
            let mut encoder = DeflateEncoder::new(Vec::new(), self.level);
            encoder.write_all(data).expect("deflate compression write");
            encoder.finish().expect("deflate compression finish")
        }
    }

    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>> {
        if self.zlib_mode {
            let mut decoder = ZlibDecoder::new(data);
            let mut result = Vec::new();
            std::io::Read::read_to_end(&mut decoder, &mut result).ok()?;
            Some(result)
        } else {
            let mut decoder = DeflateDecoder::new(data);
            let mut result = Vec::new();
            std::io::Read::read_to_end(&mut decoder, &mut result).ok()?;
            Some(result)
        }
    }

    fn algo(&self) -> CompressionAlgo {
        CompressionAlgo::Zlib
    }
}
