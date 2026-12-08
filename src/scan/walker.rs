//! Parallel directory tree walker with include/exclude filtering.
//!
//! Walks a directory tree recursively, collecting file entries with
//! metadata. Uses rayon for parallel directory traversal.
//!
//! Supports rsync's `-x` (one-file-system) and collects inode/device
//! info for `-H` (hard-links).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rayon::prelude::*;

#[cfg(target_os = "linux")]
use std::os::linux::fs::MetadataExt;
#[cfg(all(unix, not(target_os = "linux")))]
use std::os::unix::fs::MetadataExt;

use crate::transfer::proto::frame::SpecialKind;

/// A file entry discovered during tree walk.
#[derive(Debug, Clone)]
pub struct FileEntry {
    /// Absolute path to the file.
    pub path: PathBuf,
    /// Path relative to the walk root.
    pub relative_path: PathBuf,
    /// File size in bytes.
    pub size: u64,
    /// Last modification time.
    pub modified: SystemTime,
    /// Unix permission bits.
    pub mode: u32,
    /// Whether this is a directory.
    pub is_dir: bool,
    /// Whether this is a symlink.
    pub is_symlink: bool,
    /// Inode number (0 on platforms without support).
    pub ino: u64,
    /// Device number (0 on platforms without support).
    pub dev: u64,
    /// Number of hard links (0 = unknown).
    pub nlink: u64,
    /// Raw `st_rdev` for device nodes; 0 otherwise and on non-Unix.
    pub rdev: u64,
    /// Set for special files (`-D`); `None` for regular files, dirs, symlinks.
    pub special: Option<SpecialKind>,
}

/// Tree walker with include/exclude pattern filtering.
#[derive(Debug, Clone, Default)]
pub struct Walker {
    /// Glob patterns for exclusion.
    excludes: Vec<glob::Pattern>,
    /// Glob patterns for inclusion (if empty, include all).
    includes: Vec<glob::Pattern>,
    /// Maximum depth to recurse (None = unlimited).
    max_depth: Option<usize>,
    /// Whether to follow symlinks.
    follow_symlinks: bool,
    /// Don't cross filesystem boundaries (-x).
    one_file_system: bool,
    /// Device ID of the root directory (for -x).
    root_device: u64,
    /// Enumerate character/block device nodes (-D / --devices).
    include_devices: bool,
    /// Enumerate FIFOs (--specials).
    include_specials: bool,
}

impl Walker {
    /// Create a new walker with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an exclusion pattern.
    pub fn exclude(&mut self, pattern: &str) {
        if let Ok(p) = glob::Pattern::new(pattern) {
            self.excludes.push(p);
        }
    }

    /// Add an inclusion pattern.
    pub fn include(&mut self, pattern: &str) {
        if let Ok(p) = glob::Pattern::new(pattern) {
            self.includes.push(p);
        }
    }

    /// Set maximum recursion depth.
    pub fn set_max_depth(&mut self, depth: usize) {
        self.max_depth = Some(depth);
    }

    /// Set whether to follow symlinks.
    pub fn set_follow_symlinks(&mut self, follow: bool) {
        self.follow_symlinks = follow;
    }

    /// Enable one-file-system mode: directories on a different device
    /// than the root are skipped.
    pub fn set_one_file_system(&mut self, enabled: bool) {
        self.one_file_system = enabled;
    }

    /// Enumerate character/block device nodes (`-D` / `--devices`).
    pub fn set_include_devices(&mut self, enabled: bool) {
        self.include_devices = enabled;
    }

    /// Enumerate FIFOs (`--specials`).
    pub fn set_include_specials(&mut self, enabled: bool) {
        self.include_specials = enabled;
    }

    /// Walk the directory tree starting from `root`.
    ///
    /// Returns a list of matching entries: regular files, symlinks and
    /// directories (`is_dir` set) — directories included so empty ones
    /// survive a sync.  The walk root itself is never an entry.
    /// Special files are included only when enabled via
    /// [`set_include_devices`](Self::set_include_devices) /
    /// [`set_include_specials`](Self::set_include_specials).
    pub fn walk(&self, root: &Path) -> Vec<FileEntry> {
        let root = root.to_path_buf();

        // Capture root device for -x
        if self.one_file_system {
            if let Ok(meta) = std::fs::metadata(&root) {
                // self.root_device is set before recursion
                let dev = device_id(&meta);
                // We can't mutate self, so we create a clone with updated root_device
                let mut walker = self.clone();
                walker.root_device = dev;
                let mut entries = Vec::new();
                walker.walk_recursive(&root, &root, 0, &mut entries);
                return entries;
            }
        }

        let mut entries = Vec::new();
        self.walk_recursive(&root, &root, 0, &mut entries);
        entries
    }

    /// Parallel walk using rayon: walks top-level children in parallel.
    pub fn walk_parallel(&self, root: &Path) -> Vec<FileEntry> {
        let root_arc = Arc::new(root.to_path_buf());

        self.collect_dirs(&root_arc)
    }

    /// Collect all entries by walking the tree sequentially (single-threaded).
    fn walk_recursive(
        &self,
        root: &Path,
        current: &Path,
        depth: usize,
        entries: &mut Vec<FileEntry>,
    ) {
        if let Some(max_depth) = self.max_depth {
            if depth > max_depth {
                return;
            }
        }

        let Ok(read_dir) = std::fs::read_dir(current) else {
            return;
        };

        for entry in read_dir.flatten() {
            let path = entry.path();

            // Check if path should be excluded
            if self.is_excluded(&path, root) {
                continue;
            }

            let Ok(metadata) = entry.metadata() else {
                continue;
            };

            let is_dir = metadata.is_dir();
            let is_symlink = entry.file_type().ok().is_some_and(|t| t.is_symlink());

            if is_symlink && !self.follow_symlinks {
                // Record symlink as an entry
                if let Some(entry) = self.make_entry(&path, &metadata, root) {
                    entries.push(entry);
                }
                continue;
            }

            // Special files (-D): char/block gated by --devices, FIFOs
            // by --specials. Sockets are never enumerated.
            if let Some(kind) = SpecialKind::from_metadata(&metadata) {
                let allowed = match kind {
                    SpecialKind::Char | SpecialKind::Block => self.include_devices,
                    SpecialKind::Fifo => self.include_specials,
                };
                if allowed {
                    if let Some(entry) = self.make_entry(&path, &metadata, root) {
                        entries.push(entry);
                    }
                }
                continue;
            }

            if is_dir {
                // -x: skip directories on a different device
                if self.one_file_system && device_id(&metadata) != self.root_device {
                    continue;
                }
                // Emit the directory itself so empty directories survive a
                // sync; then recurse.
                if let Some(entry) = self.make_entry(&path, &metadata, root) {
                    entries.push(entry);
                }
                self.walk_recursive(root, &path, depth + 1, entries);
            } else if metadata.is_file() {
                if let Some(entry) = self.make_entry(&path, &metadata, root) {
                    entries.push(entry);
                }
            }
        }
    }

    /// Collect immediate subdirectories (for parallel dispatch).
    fn collect_dirs(&self, root: &Path) -> Vec<FileEntry> {
        let mut entries = Vec::new();

        let Ok(read_dir) = std::fs::read_dir(root) else {
            return entries;
        };

        let dirs: Vec<PathBuf> = read_dir
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.path())
            .collect();

        // Walk directories in parallel
        let sub_entries: Vec<Vec<FileEntry>> = dirs
            .par_iter()
            .map(|dir| {
                let mut local = Vec::new();
                self.walk_recursive(root, dir, 1, &mut local);
                local
            })
            .collect();

        for mut sub in sub_entries {
            entries.append(&mut sub);
        }

        // Also collect files directly in root
        self.walk_recursive(root, root, 0, &mut entries);

        entries
    }

    /// Check if a path should be excluded.
    fn is_excluded(&self, path: &Path, root: &Path) -> bool {
        let relative = path.strip_prefix(root).unwrap_or(path);

        let path_str = relative.to_string_lossy();

        // Check exclude patterns
        for pattern in &self.excludes {
            if pattern.matches(&path_str) || pattern.matches(&path.to_string_lossy()) {
                return true;
            }
        }

        // If include patterns exist, check inclusion
        if !self.includes.is_empty() {
            let included = self
                .includes
                .iter()
                .any(|p| p.matches(&path_str) || p.matches(&path.to_string_lossy()));
            if !included {
                return true;
            }
        }

        false
    }

    /// Create a `FileEntry` from a path and metadata.
    fn make_entry(
        &self,
        path: &Path,
        metadata: &std::fs::Metadata,
        root: &Path,
    ) -> Option<FileEntry> {
        let relative = path.strip_prefix(root).ok()?;

        let (ino, dev, nlink, rdev) = inode_info(metadata);

        Some(FileEntry {
            path: path.to_path_buf(),
            relative_path: relative.to_path_buf(),
            size: metadata.len(),
            modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            mode: Self::mode_from_metadata(metadata),
            is_dir: metadata.is_dir(),
            is_symlink: metadata.is_symlink(),
            ino,
            dev,
            nlink,
            rdev,
            special: SpecialKind::from_metadata(metadata),
        })
    }

    #[cfg(unix)]
    fn mode_from_metadata(metadata: &std::fs::Metadata) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode()
    }

    #[cfg(not(unix))]
    fn mode_from_metadata(_metadata: &std::fs::Metadata) -> u32 {
        0o644
    }
}

// ── Platform helpers ──────────────────────────────────────────

/// Extract inode/device/nlink/rdev from metadata (0 on non-Unix).
#[cfg(unix)]
fn inode_info(metadata: &std::fs::Metadata) -> (u64, u64, u64, u64) {
    (
        metadata.st_ino(),
        metadata.st_dev(),
        metadata.st_nlink(),
        metadata.st_rdev(),
    )
}

/// Extract inode/device/nlink/rdev from metadata (0 on non-Unix).
#[cfg(not(unix))]
fn inode_info(_metadata: &std::fs::Metadata) -> (u64, u64, u64, u64) {
    (0, 0, 0, 0)
}

/// Get device ID from metadata (0 on non-Unix).
#[cfg(unix)]
fn device_id(metadata: &std::fs::Metadata) -> u64 {
    metadata.st_dev()
}

/// Get device ID from metadata (0 on non-Unix).
#[cfg(not(unix))]
fn device_id(_metadata: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_includes_directories_but_not_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/f.txt"), b"x").unwrap();

        let entries = Walker::new().walk(dir.path());
        let mut rels: Vec<String> = entries
            .iter()
            .map(|e| {
                assert!(!e.relative_path.is_absolute());
                assert!(
                    !e.relative_path.as_os_str().is_empty(),
                    "walk root must not be emitted"
                );
                e.relative_path.to_string_lossy().into_owned()
            })
            .collect();
        rels.sort();
        assert_eq!(rels, ["empty", "sub", "sub/f.txt"]);

        let dirs: Vec<&str> = entries
            .iter()
            .filter(|e| e.is_dir)
            .map(|e| e.relative_path.to_str().unwrap())
            .collect();
        assert_eq!(dirs.len(), 2);
        assert!(entries.iter().any(|e| !e.is_dir && e.size == 1));
    }

    #[cfg(unix)]
    #[test]
    fn walk_enumerates_fifos_only_when_specials_enabled() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o640) }, 0);
        std::fs::set_permissions(&fifo, std::fs::Permissions::from_mode(0o640)).unwrap();

        // Off by default: FIFOs are invisible to a plain walk.
        let entries = Walker::new().walk(dir.path());
        assert!(
            entries.iter().all(|e| e.relative_path != Path::new("pipe")),
            "FIFO leaked into a walk without --specials"
        );

        let mut walker = Walker::new();
        walker.set_include_specials(true);
        let entries = walker.walk(dir.path());
        let entry = entries
            .iter()
            .find(|e| e.relative_path == Path::new("pipe"))
            .expect("FIFO listed when specials enabled");
        assert!(!entry.is_dir);
        assert!(!entry.is_symlink);
        assert_eq!(entry.mode & 0o7777, 0o640);
    }
}
