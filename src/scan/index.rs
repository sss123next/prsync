//! Persistent chunk index for warm-start performance.
//!
//! Stores chunk hashes alongside files so that repeated syncs of
//! unchanged files skip the chunking + hashing phase entirely.
//!
//! # Layout
//!
//! Index files are stored under `<root>/.prsync/index/<relpath>.idx`,
//! mirroring the source tree structure. Each index is a compact binary
//! record keyed by file mtime + size for staleness detection.
//!
//! # Algorithm
//!
//! 1. Before chunking a file, check `.prsync/index/<relpath>.idx`
//! 2. If index exists AND mtime + size match, reuse stored chunks
//! 3. If file changed, re-chunk and update index
//! 4. Stale indexes are silently deleted

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};

use crate::hash;
use crate::io::mmap_io::MappedFile;
use crate::scan::chunker::{Chunk, Chunker};

use super::walker::FileEntry;

/// A single chunk entry in the persistent index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexChunk {
    /// Offset in the source file.
    pub offset: u64,
    /// Chunk length in bytes.
    pub length: u32,
    /// xxh128 hash of chunk content.
    pub hash: [u8; 16],
}

/// Persistent chunk index for one file.
///
/// Serialised as a compact binary record:
///
/// ```text
/// [magic: u32 = 0x5053594E]  ("PSYN" little-endian)
/// [version: u32 = 2]
/// [mtime_secs: i64]           (seconds since epoch, signed for pre-1970)
/// [mtime_nsecs: u32]          (nanoseconds, 0..999_999_999)
/// [file_size: u64]
/// [chunk_count: u32]
/// [chunks: ChunkEntry × chunk_count]
///   ChunkEntry:
///     [offset: u64]
///     [length: u32]
///     [hash: 16 bytes]
/// ```
#[derive(Debug, Clone)]
pub struct ChunkIndex {
    /// Original file path.
    pub path: PathBuf,
    /// Stored chunks.
    pub chunks: Vec<IndexChunk>,
    /// File mtime at index creation.
    pub file_mtime: SystemTime,
    /// File size at index creation.
    pub file_size: u64,
}

// Magic and version for binary format
const INDEX_MAGIC: u32 = 0x5053594E; // "PSYN"
const INDEX_VERSION: u32 = 2;

impl ChunkIndex {
    /// Build an index from an already-chunked file.
    ///
    /// `chunks` must contain the complete chunk list with hashes filled in.
    pub fn from_chunks(path: PathBuf, chunks: &[Chunk], file_size: u64) -> Result<Self> {
        let metadata = std::fs::metadata(&path)
            .with_context(|| format!("failed to stat file for index: {}", path.display()))?;

        let file_mtime = metadata
            .modified()
            .with_context(|| format!("failed to read mtime: {}", path.display()))?;

        let index_chunks: Vec<IndexChunk> = chunks
            .iter()
            .map(|c| IndexChunk {
                offset: c.offset,
                length: c.length,
                hash: c.hash,
            })
            .collect();

        Ok(Self {
            path,
            chunks: index_chunks,
            file_mtime,
            file_size,
        })
    }

    /// Check whether this index is still valid for a file with given
    /// mtime and size.
    ///
    /// Returns `true` if both match exactly — meaning the file content
    /// is unchanged and the chunk list can be reused.
    #[must_use]
    pub fn is_valid(&self, actual_mtime: SystemTime, actual_size: u64) -> bool {
        self.file_size == actual_size && self.file_mtime == actual_mtime
    }

    /// Convert stored chunks back to `Chunk` (for use with matcher).
    pub fn to_chunks(&self) -> Vec<Chunk> {
        self.chunks
            .iter()
            .map(|c| Chunk {
                offset: c.offset,
                length: c.length,
                hash: c.hash,
            })
            .collect()
    }

    /// Derive the index path for a file relative to a sync root.
    ///
    /// Returns `<root>/.prsync/index/<relpath>.idx`.
    fn index_path(root: &Path, relpath: &Path) -> PathBuf {
        let mut idx = root.to_path_buf();
        idx.push(".prsync");
        idx.push("index");
        idx.push(relpath);

        // Append .idx extension
        let mut name = idx.to_string_lossy().to_string();
        name.push_str(".idx");
        PathBuf::from(name)
    }

    /// Save this index to disk.
    ///
    /// Creates parent directories as needed.
    pub fn save(&self, root: &Path) -> Result<()> {
        let relpath = self.path.strip_prefix(root).unwrap_or(&self.path);

        let idx_path = Self::index_path(root, relpath);

        // Create parent directory
        if let Some(parent) = idx_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create index dir: {}", parent.display()))?;
        }

        // Serialise
        let mut buf: Vec<u8> = Vec::new();

        // Header
        buf.extend_from_slice(&INDEX_MAGIC.to_le_bytes()); // magic
        buf.extend_from_slice(&INDEX_VERSION.to_le_bytes()); // version

        // File metadata
        let duration = self
            .file_mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let mtime_secs = duration.as_secs() as i64;
        let mtime_nsecs = duration.subsec_nanos();
        buf.extend_from_slice(&mtime_secs.to_le_bytes()); // mtime_secs: i64
        buf.extend_from_slice(&mtime_nsecs.to_le_bytes()); // mtime_nsecs: u32
        buf.extend_from_slice(&self.file_size.to_le_bytes()); // file_size: u64

        // Chunk count
        let count = self.chunks.len() as u32;
        buf.extend_from_slice(&count.to_le_bytes());

        // Chunks
        for chunk in &self.chunks {
            buf.extend_from_slice(&chunk.offset.to_le_bytes());
            buf.extend_from_slice(&chunk.length.to_le_bytes());
            buf.extend_from_slice(&chunk.hash);
        }

        std::fs::write(&idx_path, &buf)
            .with_context(|| format!("failed to write index: {}", idx_path.display()))?;

        Ok(())
    }

    /// Load an index for a file, if it exists and is valid.
    ///
    /// Checks that the index was created for the *same* file (mtime + size
    /// match). If stale, the index file is silently deleted and `None` is
    /// returned.
    pub fn load(root: &Path, file: &FileEntry) -> Result<Option<Self>> {
        let relpath = file.path.strip_prefix(root).unwrap_or(&file.path);

        let idx_path = Self::index_path(root, relpath);

        if !idx_path.exists() {
            return Ok(None);
        }

        let data = std::fs::read(&idx_path)
            .with_context(|| format!("failed to read index: {}", idx_path.display()))?;

        match Self::deserialize(&data, &file.path, file.modified, file.size) {
            Ok(Some(idx)) => Ok(Some(idx)),
            Ok(None) => {
                // Stale — delete
                let _ = std::fs::remove_file(&idx_path);
                Ok(None)
            }
            Err(e) => {
                // Corrupt — delete and return None
                let _ = std::fs::remove_file(&idx_path);
                eprintln!(
                    "prsync: warning — corrupt index {}, removed: {e:#}",
                    idx_path.display()
                );
                Ok(None)
            }
        }
    }

    /// Deserialise an index from bytes, validating against file metadata.
    ///
    /// Returns `None` if the index is stale (mtime or size mismatch).
    fn deserialize(
        data: &[u8],
        path: &Path,
        actual_mtime: SystemTime,
        actual_size: u64,
    ) -> Result<Option<Self>> {
        use std::io::Read;

        let mut cursor = std::io::Cursor::new(data);

        // Read header
        let mut magic_buf = [0u8; 4];
        cursor.read_exact(&mut magic_buf)?;
        let magic = u32::from_le_bytes(magic_buf);
        if magic != INDEX_MAGIC {
            anyhow::bail!("bad magic: {:#x}", magic);
        }

        let mut ver_buf = [0u8; 4];
        cursor.read_exact(&mut ver_buf)?;
        let version = u32::from_le_bytes(ver_buf);
        if version != INDEX_VERSION {
            anyhow::bail!("unsupported version: {version}");
        }

        // File metadata
        let mut mtime_buf = [0u8; 8];
        cursor.read_exact(&mut mtime_buf)?;
        let stored_mtime_secs = i64::from_le_bytes(mtime_buf);

        let mut nsec_buf = [0u8; 4];
        cursor.read_exact(&mut nsec_buf)?;
        let stored_mtime_nsecs = u32::from_le_bytes(nsec_buf);

        let mut size_buf = [0u8; 8];
        cursor.read_exact(&mut size_buf)?;
        let stored_size = u64::from_le_bytes(size_buf);

        // Convert stored mtime back to SystemTime (full nanosecond precision)
        let stored_mtime = if stored_mtime_secs >= 0 {
            std::time::UNIX_EPOCH
                .checked_add(std::time::Duration::new(
                    stored_mtime_secs as u64,
                    stored_mtime_nsecs,
                ))
                .unwrap_or(std::time::UNIX_EPOCH)
        } else {
            std::time::UNIX_EPOCH // fallback for pre-1970 timestamps
        };

        // Staleness check
        if stored_size != actual_size || stored_mtime != actual_mtime {
            return Ok(None);
        }

        // Chunk count
        let mut count_buf = [0u8; 4];
        cursor.read_exact(&mut count_buf)?;
        let count = u32::from_le_bytes(count_buf) as usize;

        // Chunks
        let mut chunks = Vec::with_capacity(count);
        for _ in 0..count {
            let mut offset_buf = [0u8; 8];
            cursor.read_exact(&mut offset_buf)?;
            let offset = u64::from_le_bytes(offset_buf);

            let mut len_buf = [0u8; 4];
            cursor.read_exact(&mut len_buf)?;
            let length = u32::from_le_bytes(len_buf);

            let mut hash = [0u8; 16];
            cursor.read_exact(&mut hash)?;

            chunks.push(IndexChunk {
                offset,
                length,
                hash,
            });
        }

        Ok(Some(Self {
            path: path.to_path_buf(),
            chunks,
            file_mtime: actual_mtime,
            file_size: actual_size,
        }))
    }

    /// Batch-load indexes for a list of files.
    ///
    /// Returns a map of relative path → valid index for files that have
    /// one. Files without a valid index are simply absent from the map.
    pub fn load_many(root: &Path, files: &[FileEntry]) -> Result<Vec<(FileEntry, ChunkIndex)>> {
        // Filter out directories and symlinks — we only index regular files
        let mut result = Vec::new();
        for file in files {
            if file.is_dir || file.is_symlink {
                continue;
            }
            if let Some(idx) = Self::load(root, file)? {
                result.push((file.clone(), idx));
            }
        }
        Ok(result)
    }

    /// Remove stale indexes for files that no longer exist.
    ///
    /// Walks the `.prsync/index/` directory and removes entries whose
    /// corresponding source files are absent from `current_files`.
    pub fn prune_deleted(root: &Path, current_files: &[FileEntry]) -> Result<()> {
        let index_dir = root.join(".prsync").join("index");
        if !index_dir.exists() {
            return Ok(());
        }

        let current_set: std::collections::HashSet<PathBuf> = current_files
            .iter()
            .filter_map(|f| f.path.strip_prefix(root).ok().map(|r| r.to_path_buf()))
            .collect();

        Self::prune_recursive(&index_dir, root, &current_set)?;

        Ok(())
    }

    /// Recursively prune index files.
    fn prune_recursive(
        dir: &Path,
        root: &Path,
        current: &std::collections::HashSet<PathBuf>,
    ) -> Result<()> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(());
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                Self::prune_recursive(&path, root, current)?;
                // Remove empty directory
                if path.read_dir().is_ok_and(|mut d| d.next().is_none()) {
                    let _ = std::fs::remove_dir(&path);
                }
            } else if path.extension().is_some_and(|e| e == "idx") {
                // Derive original relative path: strip .prsync/index/ prefix and .idx suffix
                let idx_root = root.join(".prsync").join("index");
                if let Ok(rel) = path.strip_prefix(&idx_root) {
                    // Remove .idx extension
                    let rel_no_ext = rel.with_extension("");
                    if !current.contains(&rel_no_ext.to_path_buf()) {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }

        Ok(())
    }

    /// Build an index from scratch (chunk + hash) and save it.
    ///
    /// This is a convenience wrapper for the common warm-start pattern.
    pub fn build_and_save(root: &Path, file: &FileEntry, target_size: u64) -> Result<Vec<Chunk>> {
        let mapped = MappedFile::open(&file.path)
            .with_context(|| format!("failed to mmap: {}", file.path.display()))?;
        let data = mapped.as_slice();

        let chunker = Chunker::new(data.len() as u64, target_size);
        let mut chunks = chunker.chunk_all(data);

        // Hash all chunks
        for chunk in &mut chunks {
            let start = chunk.offset as usize;
            let end = start + chunk.length as usize;
            chunk.hash = hash::hash_default(&data[start..end]);
        }

        // Build and save index
        let index = ChunkIndex::from_chunks(file.path.clone(), &chunks, data.len() as u64)?;
        index.save(root)?;

        Ok(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_index_roundtrip() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-index-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let file_path = dir.join("test.bin");
        let content = b"Hello, prsync index roundtrip test!";
        std::fs::write(&file_path, content)?;

        // Chunk and hash
        let mapped = MappedFile::open(&file_path)?;
        let data = mapped.as_slice();
        let chunker = Chunker::new(data.len() as u64, 64);
        let mut chunks = chunker.chunk_all(data);
        for chunk in &mut chunks {
            let start = chunk.offset as usize;
            let end = start + chunk.length as usize;
            chunk.hash = hash::hash_default(&data[start..end]);
        }

        let file_size = data.len() as u64;

        // Build index
        let index = ChunkIndex::from_chunks(file_path.clone(), &chunks, file_size)?;
        assert_eq!(index.chunks.len(), chunks.len());
        assert_eq!(index.file_size, file_size);

        // Save
        index.save(&dir)?;

        // Create FileEntry for loading
        let metadata = std::fs::metadata(&file_path)?;
        let entry = FileEntry {
            path: file_path.clone(),
            relative_path: PathBuf::from("test.bin"),
            size: file_size,
            modified: metadata.modified()?,
            mode: 0o644,
            is_dir: false,
            is_symlink: false,
            ino: 0,
            dev: 0,
            nlink: 0,
            rdev: 0,
            special: None,
        };

        // Load
        let loaded = ChunkIndex::load(&dir, &entry)?.expect("index should load successfully");
        assert_eq!(loaded.chunks.len(), chunks.len());
        assert_eq!(loaded.file_size, file_size);

        // Verify chunk data matches
        for (orig, loaded_chunk) in chunks.iter().zip(&loaded.chunks) {
            assert_eq!(orig.offset, loaded_chunk.offset);
            assert_eq!(orig.length, loaded_chunk.length);
            assert_eq!(orig.hash, loaded_chunk.hash);
        }

        Ok(())
    }

    #[test]
    fn test_stale_index_detected() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-index-stale-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let file_path = dir.join("stale.txt");
        std::fs::write(&file_path, b"original content")?;

        let mapped = MappedFile::open(&file_path)?;
        let data = mapped.as_slice();
        let chunker = Chunker::new(data.len() as u64, 64);
        let mut chunks = chunker.chunk_all(data);
        for chunk in &mut chunks {
            let start = chunk.offset as usize;
            let end = start + chunk.length as usize;
            chunk.hash = hash::hash_default(&data[start..end]);
        }

        let index = ChunkIndex::from_chunks(file_path.clone(), &chunks, data.len() as u64)?;
        index.save(&dir)?;

        // Modify the file (different content)
        std::fs::write(&file_path, b"modified content (different)")?;

        // Wait for mtime to change (some filesystems have 1s granularity)
        std::thread::sleep(Duration::from_secs(1));

        let metadata = std::fs::metadata(&file_path)?;
        let entry = FileEntry {
            path: file_path.clone(),
            relative_path: PathBuf::from("stale.txt"),
            size: data.len() as u64,
            modified: metadata.modified()?,
            mode: 0o644,
            is_dir: false,
            is_symlink: false,
            ino: 0,
            dev: 0,
            nlink: 0,
            rdev: 0,
            special: None,
        };

        // Also update the file_size since we wrote different content
        let entry = FileEntry {
            size: std::fs::metadata(&file_path)?.len(),
            ..entry
        };

        // Load should return None (stale)
        let loaded = ChunkIndex::load(&dir, &entry)?;
        assert!(loaded.is_none(), "stale index should return None");

        Ok(())
    }

    #[test]
    fn test_prune_deleted() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-index-prune-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let file_path = dir.join("todelete.bin");
        std::fs::write(&file_path, b"will be deleted")?;

        let mapped = MappedFile::open(&file_path)?;
        let data = mapped.as_slice();
        let chunker = Chunker::new(data.len() as u64, 64);
        let mut chunks = chunker.chunk_all(data);
        for chunk in &mut chunks {
            chunk.hash =
                hash::hash_default(&data[chunk.offset as usize..][..chunk.length as usize]);
        }

        let index = ChunkIndex::from_chunks(file_path.clone(), &chunks, data.len() as u64)?;
        index.save(&dir)?;
        assert!(dir
            .join(".prsync")
            .join("index")
            .join("todelete.bin.idx")
            .exists());

        // Delete the file and prune
        std::fs::remove_file(&file_path)?;
        ChunkIndex::prune_deleted(&dir, &[])?;

        assert!(!dir
            .join(".prsync")
            .join("index")
            .join("todelete.bin.idx")
            .exists());

        Ok(())
    }
}
