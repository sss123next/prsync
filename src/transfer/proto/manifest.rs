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
use crate::scan::chunker::Chunker;

use super::frame::{ChunkInfo, FileInfo};

#[cfg(unix)]
use std::os::unix::io::AsRawFd;

/// Build a chunk manifest for a single file.
///
/// Memory-maps the file, chunks it, hashes each chunk, and returns
/// a `FileInfo` with the full chunk list.
pub fn build_file_manifest(path: &Path, target_size: u64) -> Result<FileInfo> {
    build_file_manifest_impl(path, target_size, true)
}

/// Build a chunk manifest using streaming reads (no mmap).
///
/// Same as [`build_file_manifest`] but reads the file sequentially
/// with a sliding window instead of memory-mapping it.  Avoids
/// filling the page cache with large files, at the cost of losing
/// parallel chunk hashing.
pub fn build_file_manifest_streaming(path: &Path, target_size: u64) -> Result<FileInfo> {
    build_file_manifest_impl(path, target_size, false)
}

/// Internal implementation: if `use_mmap` is true, memory-map the file
/// and hash chunks in parallel; otherwise stream it sequentially.
fn build_file_manifest_impl(path: &Path, target_size: u64, use_mmap: bool) -> Result<FileInfo> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to stat: {}", path.display()))?;
    let file_size = metadata.len();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mode = mode_from_metadata(&metadata);

    if file_size == 0 {
        // Empty files still carry metadata.  Hard-coding mtime here used to
        // stamp the destination with epoch 0, which then never matched the
        // source again, so every later run re-transferred the file.
        return Ok(FileInfo {
            path: path.to_string_lossy().to_string(),
            size: 0,
            mtime,
            mode,
            chunk_target: target_size as u32,
            chunks: Vec::new(),
            xattrs: Vec::new(),
        });
    }

    if use_mmap && file_size <= 64 * 1024 * 1024 {
        // Small files: mmap + parallel hash.
        return build_file_manifest_mmap(path, target_size, file_size, mtime, mode);
    }

    // Large files or streaming mode: sequential read, one chunk at a time.
    build_file_manifest_read(path, target_size, file_size, mtime, mode)
}

/// mmap-based manifest builder for small files (< 64 MiB).
fn build_file_manifest_mmap(
    path: &Path,
    target_size: u64,
    file_size: u64,
    mtime: u64,
    mode: u32,
) -> Result<FileInfo> {
    use crate::io::mmap_io::MappedFile;

    let file = MappedFile::open(path)
        .with_context(|| format!("failed to mmap for manifest: {}", path.display()))?;
    let data = file.as_slice();

    let chunker = Chunker::new(file_size, target_size);
    let mut raw_chunks = chunker.chunk_all(data);

    // Hash all chunks in parallel using rayon.
    hash::hash_chunks_parallel(&mut raw_chunks, data);

    // Done reading — hint kernel to reclaim pages.
    file.drop_pages();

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
        chunk_target: target_size as u32,
        chunks,
        xattrs: Vec::new(),
    })
}

/// Streaming manifest builder — reads the file into memory and chunks.
///
/// Avoids mmap for very large files to minimise page cache impact.
/// The file is read in bounded chunks, assembled into a contiguous
/// buffer, then chunked via [`Chunker::chunk_all`] (MothCDC).
fn build_file_manifest_read(
    path: &Path,
    target_size: u64,
    file_size: u64,
    mtime: u64,
    mode: u32,
) -> Result<FileInfo> {
    // Read the entire file into memory in bounded chunks.
    let mut data = Vec::with_capacity(file_size as usize);
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to open: {}", path.display()))?;
    use std::io::Read;
    file.read_to_end(&mut data)
        .with_context(|| format!("failed to read: {}", path.display()))?;

    let chunker = Chunker::new(file_size, target_size);
    let mut raw_chunks = chunker.chunk_all(&data);

    // Hash all chunks in parallel.
    hash::hash_chunks_parallel(&mut raw_chunks, &data);

    let chunks: Vec<ChunkInfo> = raw_chunks
        .into_iter()
        .map(|c| ChunkInfo {
            offset: c.offset,
            length: c.length,
            hash: c.hash,
            data: None,
        })
        .collect();

    // Drop pages hint only if we used direct I/O or can advise.
    // For regular reads the kernel manages the page cache; we hint
    // only when the file is large enough to matter.
    #[cfg(unix)]
    if file_size > 64 * 1024 * 1024 {
        let fd = file.as_raw_fd();
        unsafe {
            libc::posix_fadvise(
                fd,
                0,
                file_size as i64,
                libc::POSIX_FADV_DONTNEED,
            );
        }
    }

    Ok(FileInfo {
        path: path.to_string_lossy().to_string(),
        size: file_size,
        mtime,
        mode,
        chunk_target: target_size as u32,
        chunks,
        xattrs: Vec::new(),
    })
}

/// Find chunks in `source` that are missing from `target` by comparing
/// chunk hashes.
///
/// Returns `ChunkRequest` containing hashes of chunks that need transfer.
pub fn find_missing_chunks(source: &FileInfo, target: &FileInfo) -> Vec<[u8; 16]> {
    let target_hashes: std::collections::HashSet<[u8; 16]> = target
        .chunks
        .iter()
        .filter(|c| c.length > 0)
        .map(|c| c.hash)
        .collect();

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
