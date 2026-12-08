//! Positional file I/O with io_uring acceleration (POSIX fallback).
//!
//! Provides `UringFile` for direct read/write at specific file offsets,
//! using `pread`/`pwrite` via `std::os::unix::fs::FileExt`.
//!
//! # io_uring (future)
//!
//! When the `uring` Cargo feature is enabled on Linux (kernel ≥ 5.10),
//! operations will be submitted through an io_uring instance using
//! `submit_and_wait()` for synchronous completion. This avoids an async
//! runtime — parallelism comes from rayon thread pools, not async tasks.
//!
//! The io_uring integration is NOT yet implemented due to API instability
//! in the `io-uring` crate. The POSIX fallback is fully functional.
//!
//! # Feature gate
//!
//! `[features]`
//! default = ["uring"]
//! uring = ["io-uring"]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// A file opened for direct positional I/O.
///
/// Wraps `std::fs::File` with `pread`/`pwrite`-based read/write at
/// specific offsets. Will use io_uring when the `uring` feature is
/// enabled and the kernel supports it (TODO).
pub struct UringFile {
    file: File,
}

impl UringFile {
    /// Open a file for positional I/O.
    ///
    /// The file is opened with read+write access. Creates the file if
    /// it doesn't exist.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        Ok(Self { file })
    }

    /// Open an existing file without truncation (for incremental sync).
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self { file })
    }

    /// Read bytes from the file at the given offset.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read_at(buf, offset)
    }

    /// Write bytes to the file at the given offset.
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        self.file.write_at(buf, offset)
    }

    /// Get the file size.
    pub fn len(&self) -> io::Result<u64> {
        self.file.metadata().map(|m| m.len())
    }

    /// Whether the file is zero-length.
    pub fn is_empty(&self) -> io::Result<bool> {
        self.len().map(|n| n == 0)
    }

    /// Set the file size (truncate or extend).
    pub fn set_len(&self, size: u64) -> io::Result<()> {
        self.file.set_len(size)
    }

    /// Sync the file to disk.
    pub fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Sync only data (not metadata).
    pub fn sync_data(&self) -> io::Result<()> {
        self.file.sync_data()
    }

    /// Get the underlying file's metadata.
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.file.metadata()
    }

    /// Get a reference to the underlying `File`.
    pub fn as_file(&self) -> &File {
        &self.file
    }

    /// Consume the wrapper and return the underlying `File`.
    pub fn into_file(self) -> File {
        self.file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_open_write_read() {
        let dir = std::env::temp_dir().join("prsync-uring-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("test.bin");
        let file = UringFile::open(&path).expect("open");

        let data = b"Hello, UringFile!";
        let written = file.write_at(0, data).expect("write_at");
        assert_eq!(written, data.len());

        let mut buf = vec![0u8; data.len()];
        let read = file.read_at(0, &mut buf).expect("read_at");
        assert_eq!(read, data.len());
        assert_eq!(&buf, data);

        drop(file);
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_sparse_write() {
        let dir = std::env::temp_dir().join("prsync-uring-sparse");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("sparse.bin");
        let file = UringFile::open(&path).expect("open");

        let data = b"sparse data";
        file.write_at(1_000_000, data).expect("write_at sparse");

        let len = file.len().expect("len");
        assert_eq!(len, 1_000_000 + data.len() as u64);

        let mut hole = vec![0xFFu8; 100];
        file.read_at(500_000, &mut hole).expect("read_at hole");
        assert_eq!(hole, vec![0u8; 100], "sparse hole should be zero-filled");

        drop(file);
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_open_existing_no_truncate() {
        let dir = std::env::temp_dir().join("prsync-uring-no-trunc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("existing.bin");
        let file = UringFile::open(&path).expect("open");
        file.write_at(100, b"tail").expect("write");
        drop(file);

        // Re-open with open_existing — should NOT truncate
        let file = UringFile::open_existing(&path).expect("open_existing");
        let len = file.len().expect("len");
        assert_eq!(len, 104, "existing file should not be truncated");
        drop(file);

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }
}
