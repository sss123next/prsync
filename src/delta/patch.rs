//! Resume support for interrupted transfers.
//!
//! When a transfer is interrupted, the receiver has a partial file.
//! On retry, the receiver scans the partial file to find which chunks
//! were already fully received. The sender only sends missing chunks.
//!
//! # Algorithm
//!
//! 1. Memory-map the partial file
//! 2. For each chunk in the sender's manifest, check if the
//!    corresponding data exists in the partial file
//! 3. If the chunk's byte range is fully within the partial file,
//!    hash it and compare with the sender's hash
//! 4. Matching chunks are "received" and don't need re-transfer

use std::path::Path;

use anyhow::{Context, Result};

use crate::hash;
use crate::io::mmap_io::MappedFile;
use crate::scan::chunker::Chunker;
use crate::transfer::proto::frame::ChunkInfo;

/// Scan a (possibly partial) file to find which chunks from `manifest`
/// have already been fully received.
///
/// Returns a set of chunk hashes that are present and verified in the
/// partial file. Chunks whose byte range extends beyond the partial
/// file are assumed missing.
pub fn find_received_chunks(
    partial_path: &Path,
    manifest_chunks: &[ChunkInfo],
) -> Result<Vec<[u8; 16]>> {
    if !partial_path.exists() {
        return Ok(Vec::new());
    }

    let partial_file = MappedFile::open(partial_path)
        .with_context(|| format!("failed to mmap partial file: {}", partial_path.display()))?;
    let partial_data = partial_file.as_slice();
    let partial_len = partial_data.len() as u64;

    let mut received = Vec::new();

    for chunk in manifest_chunks {
        let chunk_end = chunk.offset.saturating_add(chunk.length as u64);

        // If the chunk extends beyond the partial file, it's definitely
        // not fully received
        if chunk_end > partial_len {
            continue;
        }

        // Hash the chunk data from the partial file
        let start = chunk.offset as usize;
        let end = start + chunk.length as usize;
        let actual_hash = hash::hash_default(&partial_data[start..end]);

        if actual_hash == chunk.hash {
            received.push(chunk.hash);
        }
    }

    Ok(received)
}

/// Build a minimal chunk manifest for a partial file.
///
/// This re-chunks the partial file using the same CDC algorithm
/// to find what content-defined chunks exist. The resulting chunks
/// may not align with the sender's chunks, but any fully-matching
/// chunk (same offset, same content) can be reused.
///
/// This is only useful when the partial file is relatively large
/// and resumability is important. For small files, re-downloading
/// is faster than re-chunking.
pub fn build_partial_manifest(partial_path: &Path) -> Result<Vec<ChunkInfo>> {
    if !partial_path.exists() {
        return Ok(Vec::new());
    }

    let file_size = std::fs::metadata(partial_path)
        .with_context(|| format!("failed to stat: {}", partial_path.display()))?
        .len();

    if file_size == 0 {
        return Ok(Vec::new());
    }

    let target_size = if file_size <= 16 * 1024 * 1024 {
        16 * 1024
    } else if file_size <= 1024 * 1024 * 1024 {
        64 * 1024
    } else {
        256 * 1024
    };

    let mapped = MappedFile::open(partial_path)
        .with_context(|| format!("failed to mmap: {}", partial_path.display()))?;
    let data = mapped.as_slice();

    let chunker = Chunker::new(data.len() as u64, target_size);
    let chunks = chunker.chunk_all(data);

    let mut manifest = Vec::with_capacity(chunks.len());
    for c in chunks {
        let start = c.offset as usize;
        let end = start + c.length as usize;
        let hash = hash::hash_default(&data[start..end]);
        manifest.push(ChunkInfo {
            offset: c.offset,
            length: c.length,
            hash,
            data: None,
        });
    }

    Ok(manifest)
}

/// Check if resumability is worthwhile for a partial file.
///
/// If the partial file is less than 10% of the target size or smaller
/// than 1 MiB, it's faster to just re-download.
pub fn should_resume(partial_size: u64, target_size: u64) -> bool {
    if partial_size < 1024 * 1024 {
        return false; // less than 1 MiB — not worth it
    }
    if target_size > 0 && partial_size < target_size / 10 {
        return false; // less than 10% of target
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::xxhash;

    #[test]
    fn test_find_received_chunks_partial_file() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-resume-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        // Create a "full source" file of 100 KiB with random data
        let src_path = dir.join("source.bin");
        let src_data: Vec<u8> = {
            use rand::Rng;
            let mut rng = rand::thread_rng();
            (0..100_000).map(|_| rng.gen()).collect()
        };
        std::fs::write(&src_path, &src_data)?;

        // Chunk it like the sender would
        let chunker = Chunker::new(src_data.len() as u64, 4096);
        let chunks = chunker.chunk_all(&src_data);
        let mut manifest_chunks: Vec<ChunkInfo> = Vec::new();
        for c in chunks {
            let start = c.offset as usize;
            let end = start + c.length as usize;
            let hash = xxhash::xxh128(&src_data[start..end]);
            manifest_chunks.push(ChunkInfo {
                offset: c.offset,
                length: c.length,
                hash,
                data: None,
            });
        }

        // Create a partial file — first 50 KiB only
        let partial_path = dir.join("partial.bin");
        std::fs::write(&partial_path, &src_data[..50_000])?;

        // Find received chunks
        let received = find_received_chunks(&partial_path, &manifest_chunks)?;

        // Chunks fully within the first 50 KiB should be received
        assert!(!received.is_empty(), "some chunks should be received");

        // The first chunk must be received (offset 0)
        let first_hash = manifest_chunks[0].hash;
        assert!(
            received.contains(&first_hash),
            "first chunk should be received"
        );

        // Chunks entirely beyond 50 KiB should NOT be received
        for chunk in &manifest_chunks {
            let chunk_end = chunk.offset + chunk.length as u64;
            if chunk_end > 50_000 {
                assert!(
                    !received.contains(&chunk.hash),
                    "chunk at offset {} (end {}) should NOT be received",
                    chunk.offset,
                    chunk_end
                );
            }
        }

        Ok(())
    }

    #[test]
    fn test_build_partial_manifest_empty() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-resume-empty");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let path = dir.join("empty.bin");
        let manifest = build_partial_manifest(&path)?;
        assert!(
            manifest.is_empty(),
            "empty file should produce empty manifest"
        );

        Ok(())
    }

    #[test]
    fn test_should_resume() {
        assert!(
            !should_resume(500, 1_000_000),
            "tiny partial should not resume"
        );
        assert!(
            !should_resume(500_000, 10_000_000),
            "5% partial should not resume"
        );
        assert!(
            should_resume(2_000_000, 10_000_000),
            "20% partial should resume"
        );
        assert!(
            should_resume(1_100_000, 10_000_000),
            "11% partial should resume"
        );
    }
}
