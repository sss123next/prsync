//! File pre-allocation and size management.
//!
//! Provides fallocate/truncate for allocating file space before
//! writing, reducing fragmentation and improving write performance.

use std::fs::File;
use std::io;
use std::path::Path;

/// Pre-allocate space for a file.
///
/// Uses `fallocate()` on Linux (allocates physical space), or
/// `ftruncate()` / `set_len()` as fallback (allocates virtual space,
/// may still cause fragmentation on first write).
///
/// Returns the number of bytes actually allocated.
pub fn preallocate(file: &File, size: u64) -> io::Result<u64> {
    // Try fallocate first (Linux, allocates physical space)
    #[cfg(target_os = "linux")]
    {
        match fallocate_linux(file, size) {
            Ok(()) => return Ok(size),
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                // fallocate not supported on this filesystem
            }
            Err(e) => return Err(e),
        }
    }

    // Fallback: set_len (allocates virtual space / sparse file)
    file.set_len(size)?;
    Ok(size)
}

/// Linux-specific fallocate using libc.
#[cfg(target_os = "linux")]
fn fallocate_linux(file: &File, size: u64) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let fd = file.as_raw_fd();
    let ret = unsafe { libc::fallocate(fd, 0, 0, size as libc::off_t) };

    if ret == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        // EOPNOTSUPP or ENOSYS — fallocate not supported
        if err.raw_os_error() == Some(libc::EOPNOTSUPP) || err.raw_os_error() == Some(libc::ENOSYS)
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "fallocate not supported",
            ))
        } else {
            Err(err)
        }
    }
}

/// Request allocation via `fallocate(2)` with `FALLOC_FL_KEEP_SIZE`.
/// This allocates space but doesn't change the file size (useful for
/// pre-allocating beyond current size without zero-fill visible to
/// readers).
#[cfg(target_os = "linux")]
pub fn preallocate_keep_size(file: &File, offset: u64, len: u64) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let fd = file.as_raw_fd();
    let ret = unsafe {
        libc::fallocate(
            fd,
            libc::FALLOC_FL_KEEP_SIZE,
            offset as libc::off_t,
            len as libc::off_t,
        )
    };

    if ret == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EOPNOTSUPP) || err.raw_os_error() == Some(libc::ENOSYS)
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "fallocate not supported",
            ))
        } else {
            Err(err)
        }
    }
}

/// Pre-allocate space for a new file by path.
///
/// Creates the file, pre-allocates `size` bytes, and returns the
/// opened `File`.
pub fn preallocate_file(path: &Path, size: u64) -> io::Result<File> {
    let file = File::create(path)?;
    preallocate(&file, size)?;
    Ok(file)
}

/// Round up file size to the nearest block boundary (for better
/// allocation alignment).
pub fn round_up_to_block(size: u64, block_size: u64) -> u64 {
    if block_size == 0 {
        return size;
    }
    let rem = size % block_size;
    if rem == 0 {
        size
    } else {
        size + block_size - rem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_preallocate_new_file() {
        let dir = std::env::temp_dir().join("prsync-prealloc-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("test.dat");
        let size = 1_000_000;

        let mut file = preallocate_file(&path, size).expect("preallocate");
        let metadata = file.metadata().unwrap();
        assert_eq!(
            metadata.len(),
            size,
            "file size should match preallocated size"
        );

        // Write some data to verify the file is usable
        file.write_all(b"hello").unwrap();
        drop(file);

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_set_len() {
        let dir = std::env::temp_dir().join("prsync-setlen-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let path = dir.join("test.dat");
        let file = File::create(&path).unwrap();
        file.set_len(500_000).unwrap();
        let metadata = file.metadata().unwrap();
        assert_eq!(metadata.len(), 500_000);
        drop(file);

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_round_up() {
        assert_eq!(round_up_to_block(0, 4096), 0);
        assert_eq!(round_up_to_block(1, 4096), 4096);
        assert_eq!(round_up_to_block(4096, 4096), 4096);
        assert_eq!(round_up_to_block(5000, 4096), 8192);
        assert_eq!(round_up_to_block(100, 0), 100);
    }
}
