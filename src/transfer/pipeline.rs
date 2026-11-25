//! Single-thread file synchronisation pipeline.
//!
//! Phase 0 pipeline: mmap → chunk → hash → match → write_missing.
//!
//! This is deliberately sequential. Parallelism (parallel chunker,
//! hasher pool, multi-stream send) will be added in Phase 1.

use std::path::Path;

use anyhow::{Context, Result};

use crate::cli::args::Args;
use crate::delta::matcher::DeltaMatcher;
use crate::hash;
use crate::io::mmap_io::MappedFile;
use crate::io::positional::PositionalWriter;
use crate::scan::chunker::Chunker;

/// Statistics about a synchronisation operation.
#[derive(Debug, Clone, Default)]
pub struct SyncStats {
    /// Number of chunks in the source file.
    pub total_chunks: usize,
    /// Number of chunks that needed to be transferred.
    pub missing_chunks: usize,
    /// Total bytes transferred.
    pub bytes_sent: u64,
    /// Total bytes in the source file.
    pub total_bytes: u64,
}

/// Synchronise a single source file to a destination path.
///
/// Pipeline stages:
/// 1. Memory-map the source file
/// 2. Chunk with FastCDC (content-defined boundaries)
/// 3. Hash each chunk with xxh128
/// 4. Compare with destination if it exists (match chunks)
/// 5. Write missing chunks to destination at their offsets
pub fn sync_file(source: &Path, dest: &Path, args: &Args) -> Result<SyncStats> {
    if args.verbose {
        eprintln!("prsync: syncing {} → {}", source.display(), dest.display());
    }

    // Phase 1: mmap source
    let src_file = MappedFile::open(source)
        .with_context(|| format!("failed to mmap source: {}", source.display()))?;
    let src_data = src_file.as_slice();
    let file_size = src_data.len() as u64;

    if file_size == 0 {
        // Empty file — just create it
        std::fs::write(dest, b"")
            .with_context(|| format!("failed to create empty dest: {}", dest.display()))?;
        return Ok(SyncStats {
            total_bytes: 0,
            ..Default::default()
        });
    }

    // Phase 2: chunk source
    let target_size = args.effective_chunk_size(file_size);
    let chunker = Chunker::new(file_size, target_size);
    let mut src_chunks = chunker.chunk_all(src_data);

    if args.verbose {
        eprintln!(
            "prsync: {} → {} chunks, target = {}",
            source.display(),
            src_chunks.len(),
            bytes_human(target_size)
        );
    }

    // Phase 3: hash source chunks
    for chunk in &mut src_chunks {
        let start = chunk.offset as usize;
        let end = start + chunk.length as usize;
        let data = &src_data[start..end];
        chunk.hash = hash::hash_default(data);
    }

    // Phase 4: compare with destination using two-level delta matcher
    let missing = if dest.exists() {
        let dest_file = MappedFile::open(dest).with_context(|| {
            format!("failed to mmap destination: {}", dest.display())
        })?;
        let dest_data = dest_file.as_slice();

        // Build delta matcher and find chunks not in destination.
        // The matcher compares content at the same byte offset — simple
        // and correct. If CDC boundaries shifted, chunks after the shift
        // are detected as missing and re-transferred.
        let matcher = DeltaMatcher::new(src_data, dest_data);
        matcher.find_missing(&src_chunks)
    } else {
        // Destination doesn't exist — all chunks are missing
        src_chunks.clone()
    };

    if args.dry_run {
        if args.verbose {
            eprintln!(
                "prsync: DRY RUN — would transfer {} chunks ({} bytes)",
                missing.len(),
                missing.iter().map(|c| c.length as u64).sum::<u64>()
            );
        }
        return Ok(SyncStats {
            total_chunks: src_chunks.len(),
            missing_chunks: missing.len(),
            bytes_sent: missing.iter().map(|c| c.length as u64).sum(),
            total_bytes: file_size,
        });
    }

    // Phase 5: write missing chunks to destination.
    // For incremental sync, we OPEN the existing dest (no truncate)
    // and overwrite only the changed regions.
    let bytes_to_write: u64 = missing.iter().map(|c| c.length as u64).sum();
    if bytes_to_write > 0 {
        if dest.exists() {
            // Incremental: open existing file for writing, no truncation
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dest)
                .with_context(|| format!("failed to open dest for writing: {}", dest.display()))?;

            // Pre-allocate to full size if needed
            let metadata = file.metadata().ok();
            if metadata.map_or(true, |m| m.len() < file_size) {
                file.set_len(file_size).ok();
            }

            let mut writer = PositionalWriter::from_file(file, dest.display().to_string())
                .with_context(|| format!("failed to create dest writer: {}", dest.display()))?;

            for chunk in &missing {
                let start = chunk.offset as usize;
                let end = start + chunk.length as usize;
                writer
                    .write_at(chunk.offset, &src_data[start..end])
                    .with_context(|| {
                        format!("failed to write at offset {} in {}", chunk.offset, dest.display())
                    })?;
            }

            writer
                .finalize()
                .with_context(|| format!("failed to finalize dest: {}", dest.display()))?;
        } else {
            // Fresh copy: create new file
            let mut writer = PositionalWriter::new(dest, file_size)
                .with_context(|| format!("failed to create dest writer: {}", dest.display()))?;

            for chunk in &missing {
                let start = chunk.offset as usize;
                let end = start + chunk.length as usize;
                writer
                    .write_at(chunk.offset, &src_data[start..end])
                    .with_context(|| {
                        format!("failed to write at offset {} in {}", chunk.offset, dest.display())
                    })?;
            }

            writer
                .finalize()
                .with_context(|| format!("failed to finalize dest: {}", dest.display()))?;
        }
    } else if args.verbose {
        eprintln!("prsync: {} — up to date", source.display());
    }

    Ok(SyncStats {
        total_chunks: src_chunks.len(),
        missing_chunks: missing.len(),
        bytes_sent: bytes_to_write,
        total_bytes: file_size,
    })
}

/// Format bytes in human-readable form.
fn bytes_human(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", bytes, UNITS[unit_idx])
    } else {
        format!("{:.2} {}", size, UNITS[unit_idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bytes_human() {
        assert_eq!(bytes_human(0), "0 B");
        assert_eq!(bytes_human(1023), "1023 B");
        assert_eq!(bytes_human(1024), "1.00 KiB");
        assert_eq!(bytes_human(1_048_576), "1.00 MiB");
        assert_eq!(bytes_human(1_073_741_824), "1.00 GiB");
    }
}
