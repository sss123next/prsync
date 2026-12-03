//! Memory-mapped file I/O for zero-copy reading.
//!
//! Uses `memmap2` for safe cross-platform mmap with automatic
//! unmap on drop.
//!
//! # Safety
//!
//! The `MappedFile::as_slice()` method exposes a `&[u8]` from a raw
//! pointer. Safety is guaranteed by:
//! - `memmap2::Mmap` ensures the mapped region is valid during its lifetime
//! - `as_slice()` borrows `&self`, tying the slice lifetime to the `Mmap`'s
//! - The mmap is read-only, so no mutation aliasing can occur

use std::path::Path;
use anyhow::{Context, Result};

/// A memory-mapped file providing zero-copy read access.
///
/// The mapped memory is valid for the lifetime of this struct.
/// Drop is automatic and unmaps the memory.
pub struct MappedFile {
    /// The underlying mmap (dropped last to keep mapping alive).
    _mmap: memmap2::Mmap,
    /// Pointer to the mapped memory (derived from `_mmap`).
    ptr: *const u8,
    /// Length of the mapped region in bytes.
    len: usize,
}

impl MappedFile {
    /// Open and memory-map a file at the given path.
    ///
    /// The file is mapped read-only. Returns an error if the file
    /// does not exist or cannot be mapped.
    pub fn open(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)
            .with_context(|| format!("failed to open file: {}", path.display()))?;

        let mmap = unsafe {
            // SAFETY:
            // - The mmap is read-only (no mutation aliasing)
            // - The file descriptor remains valid for the mmap duration
            // - memmap2 guarantees the mapping is valid for its lifetime
            memmap2::Mmap::map(&file)
        }
        .with_context(|| format!("failed to mmap file: {}", path.display()))?;

        let ptr = mmap.as_ptr();
        let mapped_len = mmap.len();

        Ok(Self {
            _mmap: mmap,
            ptr,
            len: mapped_len,
        })
    }

    /// Return the mapped data as a byte slice.
    ///
    /// The returned slice is valid until `self` is dropped.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY:
        // - `ptr` points to valid, page-aligned memory (guaranteed by mmap)
        // - `len` bytes from `ptr` are readable (guaranteed by mmap length)
        // - The memory is not mutated (read-only mmap)
        // - The lifetime is tied to `&self` via the borrow
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Length of the mapped file in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the mapped file is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Hint the kernel to reclaim file-backed pages immediately.
    ///
    /// Call this after all reads from the mapping are complete to avoid
    /// clogging the page cache (and cgroup memory accounting) with data
    /// that won't be needed again.  Uses `MADV_DONTNEED` on the mapped
    /// range; subsequent accesses will fault the data back from disk.
    ///
    /// Safe to call multiple times, though only the first call has effect
    /// (subsequent calls are no-ops since the pages are already gone).
    #[inline]
    pub fn drop_pages(&self) {
        if self.len == 0 {
            return;
        }
        unsafe {
            // SAFETY:
            // - `ptr` is page-aligned (guaranteed by mmap).
            // - `len` is a multiple of page size (rounded up by mmap)
            //   or the file size, both valid for madvise.
            // - The mapping is still alive (Mmap is still held).
            // - MADV_DONTNEED on a shared read-only mapping discards
            //   clean pages; dirty pages (none here) would be written
            //   back first.
            libc::madvise(
                self.ptr as *mut libc::c_void,
                self.len,
                libc::MADV_DONTNEED,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mmap_small_file() {
        let dir = std::env::temp_dir().join("prsync-test-mmap");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.txt");
        std::fs::write(&path, b"hello mmap world").unwrap();

        let mapped = MappedFile::open(&path).unwrap();
        assert_eq!(mapped.as_slice(), b"hello mmap world");
        assert!(!mapped.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_mmap_large_file() {
        let dir = std::env::temp_dir().join("prsync-test-mmap-large");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("large.bin");
        let data = vec![0xABu8; 100_000];
        std::fs::write(&path, &data).unwrap();

        let mapped = MappedFile::open(&path).unwrap();
        assert_eq!(mapped.len(), 100_000);
        assert_eq!(mapped.as_slice()[..10], [0xABu8; 10]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
