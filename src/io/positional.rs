//! Positional file writer — write data at specific offsets.
//!
//! Supports pre-allocation via `fallocate` (Linux) or `ftruncate`
//! (fallback) to reduce fragmentation and ensure space availability
//! before writing.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};

/// Writer that can write data at arbitrary offsets in a file.
///
/// Useful for reconstructing files from chunks received out of order.
/// Pre-allocates the file to the full expected size on creation to
/// prevent fragmentation and ensure space is available.
pub struct PositionalWriter {
    file: std::fs::File,
    path: String,
}

impl PositionalWriter {
    /// Open (or create) a file and pre-allocate `size` bytes.
    ///
    /// The file is created if it does not exist. Pre-allocation is
    /// best-effort; failure to pre-allocate is logged but does not
    /// prevent writing.
    pub fn new(path: &Path, size: u64) -> Result<Self> {
        let file = std::fs::File::create(path)
            .with_context(|| format!("failed to create file: {}", path.display()))?;

        // Pre-allocate space to reduce fragmentation.
        if let Err(e) = file.set_len(size) {
            eprintln!(
                "warning: failed to pre-allocate {} bytes for {}: {}",
                size,
                path.display(),
                e
            );
        }

        Ok(Self {
            file,
            path: path.display().to_string(),
        })
    }

    /// Create a writer from an already-open file.
    ///
    /// Unlike `new()`, this does NOT truncate or create the file.
    /// Use this for incremental sync where the destination exists.
    pub fn from_file(file: std::fs::File, path: String) -> Result<Self> {
        Ok(Self { file, path })
    }

    /// Write `data` at the given `offset` using `pwrite64` — single
    /// syscall, no seek race, thread-safe.  Replaces the old seek+write
    /// pattern (2 syscalls).
    pub fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.write_at_pwrite(offset, data)
    }

    /// Write `data` at the given `offset` using `pwrite64` — thread-safe,
    /// no seek race.  Each caller should use its own `PositionalWriter`
    /// instance pointing to the same file (different file descriptors).
    pub fn write_at_pwrite(&self, offset: u64, data: &[u8]) -> Result<()> {
        use std::os::unix::io::AsRawFd;
        let fd = self.file.as_raw_fd();
        // SAFETY: fd is valid, offset and length are within bounds
        let ret = unsafe {
            libc::pwrite64(
                fd,
                data.as_ptr() as *const libc::c_void,
                data.len(),
                offset as i64,
            )
        };
        if ret < 0 || ret as usize != data.len() {
            anyhow::bail!(
                "pwrite64 failed at offset {} in {}: wrote {} of {} bytes",
                offset,
                self.path,
                ret.max(0),
                data.len(),
            );
        }
        Ok(())
    }

    /// Finalise and close the file.
    ///
    /// Calls `sync_all` to flush OS buffers to disk.
    /// Takes `&self` so callers with `Arc<PositionalWriter>` can call it
    /// without unwrapping (avoids races on the Arc refcount).
    pub fn finalize(&self) -> Result<()> {
        self.file
            .sync_all()
            .with_context(|| format!("fsync failed for {}", self.path))?;
        Ok(())
    }

    /// Sync written data to disk.
    pub fn sync(&mut self) -> Result<()> {
        self.file
            .sync_all()
            .with_context(|| format!("fsync failed for {}", self.path))?;
        Ok(())
    }
}

impl Write for PositionalWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_positional_write_at() {
        let dir = std::env::temp_dir().join("prsync-test-poswrite");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.bin");

        {
            let mut writer = PositionalWriter::new(&path, 100).unwrap();
            writer.write_at(0, b"hello ").unwrap();
            writer.write_at(30, b"world").unwrap();
            writer.finalize().unwrap();
        }

        let content = std::fs::read(&path).unwrap();
        assert_eq!(&content[0..6], b"hello ");
        assert_eq!(&content[30..35], b"world");
        // The rest should be zero-filled from pre-allocation
        assert_eq!(content.len(), 100);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
