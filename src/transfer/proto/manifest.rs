//! Manifest exchange — building and comparing file chunk manifests.
//!
//! The manifest is the core of the sync protocol:
//!
//! 1. Sender chunks all files, builds `FileManifest` per file
//! 2. Sender sends manifests to receiver
//! 3. Receiver compares against local files, responds with
//!    `ChunkRequest` for missing chunks
//! 4. Sender sends requested `ChunkData` frames

use std::path::Path;

use anyhow::{Context, Result};

use crate::hash;
use crate::io::mmap_io::MappedFile;
use crate::scan::chunker::Chunker;

use super::frame::{ChunkInfo, FileInfo};

/// Build a chunk manifest for a single file.
///
/// Memory-maps the file, chunks it, hashes each chunk, and returns
/// a `FileInfo` with the full chunk list.
pub fn build_file_manifest(path: &Path, target_size: u64) -> Result<FileInfo> {
    let file = MappedFile::open(path)
        .with_context(|| format!("failed to mmap for manifest: {}", path.display()))?;
    let data = file.as_slice();
    let file_size = data.len() as u64;

    if file_size == 0 {
        return Ok(FileInfo {
            path: path.to_string_lossy().to_string(),
            size: 0,
            mtime: 0,
            mode: 0o644,
            chunks: Vec::new(),
            xattrs: Vec::new(),
        });
    }

    let metadata = std::fs::metadata(path)?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mode = mode_from_metadata(&metadata);

    let chunker = Chunker::new(file_size, target_size);
    let mut raw_chunks = chunker.chunk_all(data);

    // Hash all chunks in parallel using rayon — embarrassingly parallel.
    hash::hash_chunks_parallel(&mut raw_chunks, data);

    // Convert scanner Chunks to protocol ChunkInfos (same fields).
    let chunks: Vec<ChunkInfo> = raw_chunks
        .into_iter()
        .map(|c| ChunkInfo {
            offset: c.offset,
            length: c.length,
            hash: c.hash,
            data: None,
        })
        .collect();

    Ok(FileInfo {
        path: path.to_string_lossy().to_string(),
        size: file_size,
        mtime,
        mode,
        chunks,
        xattrs: Vec::new(),
    })
}

/// Find chunks in `source` that are missing from `target` by comparing
/// chunk hashes.
///
/// Returns `ChunkRequest` containing hashes of chunks that need transfer.
pub fn find_missing_chunks(source: &FileInfo, target: &FileInfo) -> Vec<[u8; 16]> {
    let target_hashes: std::collections::HashSet<[u8; 16]> =
        target.chunks.iter().filter(|c| c.length > 0).map(|c| c.hash).collect();

    source
        .chunks
        .iter()
        .filter(|c| !target_hashes.contains(&c.hash))
        .map(|c| c.hash)
        .collect()
}

/// Extract Unix permission bits from metadata.
#[cfg(unix)]
fn mode_from_metadata(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode()
}

#[cfg(not(unix))]
fn mode_from_metadata(_metadata: &std::fs::Metadata) -> u32 {
    0o644
}

/// Collect extended attributes from a file and store them in the manifest.
///
/// Should be called after [`build_file_manifest`] when `-X`/`--xattrs`
/// is active.  On non-Linux platforms this is a no-op unless the
/// `xattr` crate supports them.
///
/// Errors are silently ignored — filesystems that don't support xattrs
/// produce an empty list.
pub fn fill_file_xattrs(info: &mut FileInfo, path: &Path) {
    let mut xattrs = Vec::new();
    let names: Vec<String> = match xattr::list(path) {
        Ok(names) => names.map(|os| os.to_string_lossy().into_owned()).collect(),
        Err(_) => return,
    };
    for name in names {
        // Skip ACL namespaces (handled separately via -A).
        if name.starts_with("system.posix_acl_") {
            continue;
        }
        if let Ok(Some(value)) = xattr::get(path, &name) {
            xattrs.push((name, value));
        }
    }
    info.xattrs = xattrs;
}

/// Collect POSIX ACLs from a file and append them to the manifest's
/// xattrs list.
///
/// Reads `system.posix_acl_access` and `system.posix_acl_default`
/// extended attributes.  Should be called after [`fill_file_xattrs`]
/// when `-A`/`--acls` is active.
///
/// Errors are silently ignored.
pub fn fill_file_acls(info: &mut FileInfo, path: &Path) {
    for acl_name in ["system.posix_acl_access", "system.posix_acl_default"] {
        if let Ok(Some(value)) = xattr::get(path, acl_name) {
            // Avoid duplicates if -X already picked them up
            if !info.xattrs.iter().any(|(n, _)| n == acl_name) {
                info.xattrs.push((acl_name.to_string(), value));
            }
        }
    }
}
