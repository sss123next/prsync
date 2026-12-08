//! Applying mode and mtime to directories.
//!
//! A directory's metadata cannot be set when the directory is created: every
//! child written afterwards bumps the parent's mtime, and a restrictive mode
//! would block the children still to come.  Callers therefore collect the
//! pairs during the transfer and flush them once the tree is complete, deepest
//! path first.

/// An owned directory whose mode/mtime still have to be applied.
#[derive(Debug, Clone)]
pub struct DirMeta {
    /// Absolute destination path.
    pub path: std::path::PathBuf,
    /// Unix permission bits to set.
    pub mode: u32,
    /// Modification time (UNIX epoch seconds) to set.
    pub mtime: u64,
}

/// Set mode and mtime on one directory, reporting failures.
///
/// atime is left untouched (`UTIME_OMIT`), matching how the file receive path
/// restores timestamps.
pub fn apply(entry: &DirMeta, verbose: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) =
            std::fs::set_permissions(&entry.path, std::fs::Permissions::from_mode(entry.mode))
        {
            eprintln!(
                "prsync: warning: failed to set mode for {}: {e}",
                entry.path.display()
            );
        }
        let times = [
            libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT,
            },
            libc::timespec {
                tv_sec: entry.mtime as i64,
                tv_nsec: 0,
            },
        ];
        let cpath =
            std::ffi::CString::new(entry.path.as_os_str().as_encoded_bytes()).unwrap_or_default();
        if cpath.as_bytes().is_empty() {
            return;
        }
        let ret = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
        if ret != 0 && verbose {
            eprintln!(
                "prsync: warning: failed to set mtime for {}: {}",
                entry.path.display(),
                std::io::Error::last_os_error()
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (entry, verbose);
    }
}

/// Flush a batch of directories: deepest first, so an early restrictive parent
/// mode (0o000) cannot block chmod/utimensat on the children below it.
pub fn flush(entries: &mut Vec<DirMeta>, verbose: bool) {
    entries.sort_by_key(|e| std::cmp::Reverse(e.path.components().count()));
    for entry in entries.iter() {
        apply(entry, verbose);
    }
    entries.clear();
}
