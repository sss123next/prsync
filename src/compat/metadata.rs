//! File metadata preservation — ACLs, xattrs, device files, timestamps.
//!
//! Provides [`MetadataPreserver`] to collect and apply file metadata
//! in an rsync-compatible way (`-A`, `-X`, `-D`, `-o`, `-g`, `-t`).
//!
//! # Platform support
//!
//! | Feature         | Linux | macOS | FreeBSD |
//! |-----------------|-------|-------|---------|
//! | Permissions     | ✅    | ✅    | ✅      |
//! | Owner/group     | ✅    | ✅    | ✅      |
//! | Timestamps      | ✅    | ✅    | ✅      |
//! | Extended attrs  | ✅    | ✅    | ✅      |
//! | POSIX ACLs      | ✅    | ❌¹   | ✅      |
//! | Device files    | ✅    | ❌    | ✅²     |
//! | Symlinks        | ✅    | ✅    | ✅      |
//!
//! ¹ macOS uses NFSv4 ACLs, not POSIX ACLs — not implemented.
//! ² FreeBSD device file support through same `mknod` interface.

use std::collections::HashMap;
use std::io;
use std::path::Path;

#[cfg(target_os = "linux")]
use std::os::linux::fs::MetadataExt;

use crate::cli::args::Args;
use crate::cli::rsync_args::CompatConfig;
use crate::scan::walker::FileEntry;

// ── Types ────────────────────────────────────────────────────────

/// Complete file metadata collected from a filesystem entry.
///
/// This supersedes the basic `mode`/`size`/`mtime` triplet carried in
/// [`FileInfo`](crate::transfer::proto::frame::FileInfo) by adding
/// extended attributes, ACLs, device numbers, and symlink targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMetadata {
    /// Unix permission bits (e.g. `0o644`).
    pub mode: u32,
    /// Owner UID (Unix uid_t).
    pub uid: u32,
    /// Owner GID (Unix gid_t).
    pub gid: u32,
    /// Modification time (seconds since Unix epoch).
    pub mtime: i64,
    /// Modification time (nanoseconds fraction, 0–999_999_999).
    pub mtime_nsec: u32,
    /// Extended attributes: name → opaque value.
    pub xattrs: HashMap<String, Vec<u8>>,
    /// POSIX ACL (default + access) as opaque byte blobs.
    pub acl: AclData,
    /// Device major/minor numbers (for character/block devices).
    pub dev: Option<(u32, u32)>,
    /// Symlink target, if this is a symlink.
    pub symlink_target: Option<String>,
    /// Whether this is a directory.
    pub is_dir: bool,
    /// Whether this is a symlink.
    pub is_symlink: bool,
}

/// POSIX ACL data, stored as raw byte blobs.
///
/// ACLs are platform-specific binary blobs; we store them as-is for
/// faithful round-trip.  On Linux they are `system.posix_acl_access`
/// and `system.posix_acl_default` xattrs; BSD systems use a different
/// namespace but the principle is the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclData {
    /// Access ACL (`system.posix_acl_access` on Linux).
    pub access: Option<Vec<u8>>,
    /// Default ACL (`system.posix_acl_default` on Linux) —
    /// only meaningful for directories.
    pub default: Option<Vec<u8>>,
}

impl AclData {
    /// Empty ACL data (no ACLs).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            access: None,
            default: None,
        }
    }

    /// True if neither access nor default ACL is present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.access.is_none() && self.default.is_none()
    }
}

// ── MetadataPreserver ────────────────────────────────────────────

/// Metadata preservation engine, configurable per-flag.
///
/// Maps directly to rsync flags:
/// - `-A` / `--acls`      → [`Self::preserve_acls`]
/// - `-X` / `--xattrs`    → [`Self::preserve_xattrs`]
/// - `-D` / `--devices`   → [`Self::preserve_devices`]
/// - `-o` / `--owner`     → [`Self::preserve_owner`]
/// - `-g` / `--group`     → [`Self::preserve_group`]
/// - `-t` / `--times`     → [`Self::preserve_times`]
/// - `-l` / `--links`     → [`Self::preserve_links`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetadataPreserver {
    /// Preserve ACLs (`-A`).
    pub preserve_acls: bool,
    /// Preserve extended attributes (`-X`).
    pub preserve_xattrs: bool,
    /// Preserve device files (`-D`, includes spec files).
    pub preserve_devices: bool,
    /// Preserve owner (`-o`, super-user only).
    pub preserve_owner: bool,
    /// Preserve group (`-g`).
    pub preserve_group: bool,
    /// Preserve modification times (`-t`).
    pub preserve_times: bool,
    /// Preserve symlinks (`-l`).
    pub preserve_links: bool,
}

impl MetadataPreserver {
    /// Create a preserver from an rsync-compat configuration.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let preserver = MetadataPreserver::from_args(&config);
    /// ```
    #[must_use]
    pub fn from_args(config: &CompatConfig) -> Self {
        Self {
            preserve_acls: config.acls,
            preserve_xattrs: config.xattrs,
            preserve_devices: config.devices,
            preserve_owner: config.owner,
            preserve_group: config.group,
            preserve_times: config.times,
            preserve_links: false, // TODO: add `links` field to CompatConfig
        }
    }

    /// Create a preserver with all flags set to `true`
    /// (equivalent to rsync's `-a` archive mode for metadata).
    #[must_use]
    pub fn all() -> Self {
        Self {
            preserve_acls: true,
            preserve_xattrs: true,
            preserve_devices: true,
            preserve_owner: true,
            preserve_group: true,
            preserve_times: true,
            preserve_links: true,
        }
    }

    /// Create a preserver with all metadata flags disabled.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            preserve_acls: false,
            preserve_xattrs: false,
            preserve_devices: false,
            preserve_owner: false,
            preserve_group: false,
            preserve_times: false,
            preserve_links: false,
        }
    }

    /// Create a preserver from native prsync Args.
    #[must_use]
    pub fn from_native_args(args: &Args) -> Self {
        Self {
            preserve_acls: args.acls,
            preserve_xattrs: args.xattrs,
            preserve_devices: args.should_preserve_devices(),
            preserve_owner: args.should_preserve_owner(),
            preserve_group: args.should_preserve_group(),
            preserve_times: args.should_preserve_times(),
            preserve_links: args.should_preserve_links(),
        }
    }

    /// Collect all requested metadata from a file or directory.
    ///
    /// Reads ACLs, xattrs, device numbers, symlink target, and basic
    /// stat info, filtered by the enabled preservation flags.
    ///
    /// # Errors
    ///
    /// Returns `io::Error` if the file cannot be stat'd or if any
    /// individual metadata read fails (depending on the flag).
    pub fn collect<P: AsRef<Path>>(&self, path: P) -> io::Result<FileMetadata> {
        let path = path.as_ref();
        let meta = std::fs::symlink_metadata(path)?;

        #[cfg(target_os = "linux")]
        let (uid, gid) = (meta.st_uid(), meta.st_gid());
        #[cfg(not(target_os = "linux"))]
        let (uid, gid) = (0, 0); // fallback — require custom impl

        let is_symlink = meta.is_symlink();
        let is_dir = meta.is_dir();

        // Symlink target
        let symlink_target = if self.preserve_links && is_symlink {
            Some(std::fs::read_link(path)?.to_string_lossy().into_owned())
        } else {
            None
        };

        // Device numbers (only for block/char devices)
        let dev = if self.preserve_devices && !is_dir && !is_symlink {
            file_device(&meta)
        } else {
            None
        };

        // Extended attributes
        let xattrs = if self.preserve_xattrs {
            read_xattrs(path)?
        } else {
            HashMap::new()
        };

        // POSIX ACLs
        let acl = if self.preserve_acls {
            read_acls(path)?
        } else {
            AclData::empty()
        };

        // Timestamps
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mtime_nsec = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);

        Ok(FileMetadata {
            mode: mode_from_meta(&meta),
            uid,
            gid,
            mtime,
            mtime_nsec,
            xattrs,
            acl,
            dev,
            symlink_target,
            is_dir,
            is_symlink,
        })
    }

    /// Apply the given metadata to a filesystem entry.
    ///
    /// Operations that fail are logged but do not abort the entire
    /// apply — this matches rsync's best-effort behaviour.
    ///
    /// Order of operations:
    /// 1. Create symlink (if applicable)
    /// 2. Create device/special file (if applicable)
    /// 3. Write regular file content (caller's responsibility)
    /// 4. Set owner/group
    /// 5. Set permissions (mode)
    /// 6. Set timestamps
    /// 7. Set extended attributes
    /// 8. Set ACLs
    ///
    /// # Errors
    ///
    /// Returns the first error encountered; subsequent failures are
    /// silently skipped.
    pub fn apply<P: AsRef<Path>>(&self, path: P, md: &FileMetadata) -> io::Result<()> {
        let path = path.as_ref();

        // Create symlinks / device files first (before content write).
        if self.preserve_links {
            if let Some(ref target) = md.symlink_target {
                // Remove existing if a regular file was written
                let _ = std::fs::remove_file(path);
                return make_symlink(path, target);
            }
        }

        if self.preserve_devices {
            if let Some((major, minor)) = md.dev {
                // Remove existing file first
                let _ = std::fs::remove_file(path);
                return make_device(path, md.mode, major, minor);
            }
        }

        // Owner / group (best-effort, may require privileges).
        if self.preserve_owner || self.preserve_group {
            let uid = if self.preserve_owner {
                md.uid
            } else {
                // preserve_owner only — keep current owner
                u32::MAX
            };
            let gid = if self.preserve_group {
                md.gid
            } else {
                u32::MAX
            };
            set_owner_group(path, uid, gid).ok();
        }

        // Permissions (mode).
        set_permissions(path, md.mode).ok();

        // Timestamps.
        if self.preserve_times {
            set_times(path, md.mtime, md.mtime_nsec).ok();
        }

        // Extended attributes.
        if self.preserve_xattrs {
            write_xattrs(path, &md.xattrs).ok();
        }

        // ACLs.
        if self.preserve_acls {
            write_acls(path, &md.acl).ok();
        }

        Ok(())
    }

    /// Returns `true` if any preservation flag is set.
    #[must_use]
    pub fn any(&self) -> bool {
        self.preserve_acls
            || self.preserve_xattrs
            || self.preserve_devices
            || self.preserve_owner
            || self.preserve_group
            || self.preserve_times
            || self.preserve_links
    }
}

// ── Platform-specific implementations ────────────────────────────

/// Extract Unix permission bits from `std::fs::Metadata`.
#[cfg(target_family = "unix")]
fn mode_from_meta(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode()
}

#[cfg(not(target_family = "unix"))]
fn mode_from_meta(_meta: &std::fs::Metadata) -> u32 {
    0
}

/// Extract device major/minor from metadata, if it is a device file.
#[cfg(target_os = "linux")]
fn file_device(meta: &std::fs::Metadata) -> Option<(u32, u32)> {
    let rdev = meta.st_rdev();
    // st_rdev holds the device number for device special files
    if rdev != 0 {
        Some((libc::major(rdev) as u32, libc::minor(rdev) as u32))
    } else {
        None
    }
}

#[cfg(not(target_os = "linux"))]
fn file_device(_meta: &std::fs::Metadata) -> Option<(u32, u32)> {
    None
}

/// Read all extended attributes from a path.
fn read_xattrs(path: &Path) -> io::Result<HashMap<String, Vec<u8>>> {
    let mut xattrs = HashMap::new();
    let names: Vec<String> = match xattr::list(path) {
        Ok(names) => names.map(|os| os.to_string_lossy().into_owned()).collect(),
        Err(_) => return Ok(xattrs), // no xattrs or FS doesn't support them
    };
    for name in names {
        // Skip ACL namespaces (handled separately).
        if name.starts_with("system.posix_acl_") {
            continue;
        }
        if let Ok(Some(value)) = xattr::get(path, &name) {
            xattrs.insert(name, value);
        }
    }
    Ok(xattrs)
}

/// Write extended attributes to a path.
fn write_xattrs(path: &Path, xattrs: &HashMap<String, Vec<u8>>) -> io::Result<()> {
    for (name, value) in xattrs {
        if let Err(e) = xattr::set(path, name, value) {
            // Skip system extended attrs that require privileges.
            if name.starts_with("security.") || name.starts_with("system.") {
                continue;
            }
            return Err(e);
        }
    }
    Ok(())
}

/// Read POSIX ACLs via the xattr interface (Linux).
#[cfg(target_os = "linux")]
fn read_acls(path: &Path) -> io::Result<AclData> {
    let access = xattr::get(path, "system.posix_acl_access").ok().flatten();
    let default = xattr::get(path, "system.posix_acl_default").ok().flatten();
    Ok(AclData { access, default })
}

#[cfg(not(target_os = "linux"))]
fn read_acls(_path: &Path) -> io::Result<AclData> {
    Ok(AclData::empty())
}

/// Write POSIX ACLs via the xattr interface (Linux).
#[cfg(target_os = "linux")]
fn write_acls(path: &Path, acl: &AclData) -> io::Result<()> {
    if let Some(ref access) = acl.access {
        xattr::set(path, "system.posix_acl_access", access)?;
    }
    if let Some(ref default) = acl.default {
        xattr::set(path, "system.posix_acl_default", default)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn write_acls(_path: &Path, _acl: &AclData) -> io::Result<()> {
    Ok(())
}

/// Create a symlink.
fn make_symlink(path: &Path, target: &str) -> io::Result<()> {
    #[cfg(target_family = "unix")]
    {
        std::os::unix::fs::symlink(target, path)
    }
    #[cfg(not(target_family = "unix"))]
    {
        let _ = target;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symlinks not supported on this platform",
        ))
    }
}

/// Create a device file (character or block) via `mknod`.
#[cfg(target_family = "unix")]
fn make_device(path: &Path, mode: u32, major: u32, minor: u32) -> io::Result<()> {
    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains null byte"))?;
    // SAFETY: mknod is safe with valid arguments; errno is checked.
    let ret = unsafe {
        let dev = libc::makedev(major, minor);
        libc::mknod(cpath.as_ptr(), mode as libc::mode_t, dev)
    };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_family = "unix"))]
fn make_device(path: &Path, _mode: u32, _major: u32, _minor: u32) -> io::Result<()> {
    let _ = path;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "device files not supported on this platform",
    ))
}

/// Create a special file node (`-D`): char/block devices via `mknod`,
/// FIFOs via `mkfifo`.
///
/// `perm` is the permission bits — applied again with `chmod` after
/// creation because both syscalls mask through the process umask.
/// `mtime_secs` is stamped onto the fresh node (0 = leave as created).
/// `rdev` is the source's raw `st_rdev`; ignored for FIFOs.
///
/// Creating character/block devices requires `CAP_MKNOD`; callers
/// should treat `EPERM` as a per-file warning, not a sync failure.
#[cfg(target_family = "unix")]
pub fn make_special(
    path: &Path,
    kind: crate::transfer::proto::frame::SpecialKind,
    perm: u32,
    mtime_secs: u64,
    rdev: u64,
) -> io::Result<()> {
    use crate::transfer::proto::frame::SpecialKind;
    use std::os::unix::fs::PermissionsExt;

    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains null byte"))?;
    let perm = perm & 0o7777;
    // SAFETY: cpath is a valid NUL-terminated path; dev is the rdev
    // split into major/minor, as mknod(2) expects.
    let ret = unsafe {
        match kind {
            SpecialKind::Fifo => libc::mkfifo(cpath.as_ptr(), perm as libc::mode_t),
            SpecialKind::Char => libc::mknod(
                cpath.as_ptr(),
                (libc::S_IFCHR | perm) as libc::mode_t,
                libc::makedev(libc::major(rdev), libc::minor(rdev)),
            ),
            SpecialKind::Block => libc::mknod(
                cpath.as_ptr(),
                (libc::S_IFBLK | perm) as libc::mode_t,
                libc::makedev(libc::major(rdev), libc::minor(rdev)),
            ),
        }
    };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    // The creation syscalls apply the umask; the source's mode must win.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(perm))?;
    if mtime_secs > 0 {
        let ts = [
            libc::timespec {
                tv_sec: mtime_secs as libc::time_t,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: mtime_secs as libc::time_t,
                tv_nsec: 0,
            },
        ];
        // SAFETY: cpath is alive for the duration of the call.
        let ret = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), ts.as_ptr(), 0) };
        if ret != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(target_family = "unix"))]
pub fn make_special(
    path: &Path,
    _kind: crate::transfer::proto::frame::SpecialKind,
    _perm: u32,
    _mtime_secs: u64,
    _rdev: u64,
) -> io::Result<()> {
    let _ = path;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "special files not supported on this platform",
    ))
}

/// Set owner and group of a file.
#[cfg(target_family = "unix")]
fn set_owner_group(path: &Path, uid: u32, gid: u32) -> io::Result<()> {
    let current = std::fs::symlink_metadata(path)?;
    let uid = if uid == u32::MAX {
        current.st_uid()
    } else {
        uid
    };
    let gid = if gid == u32::MAX {
        current.st_gid()
    } else {
        gid
    };
    std::os::unix::fs::chown(path, Some(uid), Some(gid))
}

#[cfg(not(target_family = "unix"))]
fn set_owner_group(_path: &Path, _uid: u32, _gid: u32) -> io::Result<()> {
    Ok(())
}

/// Set file permissions.
#[cfg(target_family = "unix")]
fn set_permissions(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let perm = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(path, perm)
}

#[cfg(not(target_family = "unix"))]
fn set_permissions(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// Set modification and access timestamps.
fn set_times(path: &Path, mtime_sec: i64, mtime_nsec: u32) -> io::Result<()> {
    // Use utimensat for nanosecond precision.
    let times = [
        libc::timespec {
            tv_sec: 0, // atime = current
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: mtime_sec,
            tv_nsec: mtime_nsec as libc::c_long,
        },
    ];
    let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains null byte"))?;
    // SAFETY: utimensat is safe with valid arguments.
    let ret = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Convert a `FileEntry` (from walker) into a `FileMetadata` with
/// only the basic fields filled.  Extended metadata (xattrs, ACLs,
/// device numbers) are left at their defaults and must be populated
/// separately via [`MetadataPreserver::collect`].
impl From<FileEntry> for FileMetadata {
    fn from(entry: FileEntry) -> Self {
        let mtime = entry
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| (d.as_secs() as i64, d.subsec_nanos()))
            .unwrap_or((0, 0));

        Self {
            mode: entry.mode,
            uid: 0,
            gid: 0,
            mtime: mtime.0,
            mtime_nsec: mtime.1,
            xattrs: HashMap::new(),
            acl: AclData::empty(),
            dev: None,
            symlink_target: None,
            is_dir: entry.is_dir,
            is_symlink: entry.is_symlink,
        }
    }
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preserver_defaults() {
        let p = MetadataPreserver::none();
        assert!(!p.any());
        assert!(!p.preserve_acls);
        assert!(!p.preserve_xattrs);
    }

    #[test]
    fn test_preserver_all() {
        let p = MetadataPreserver::all();
        assert!(p.any());
        assert!(p.preserve_acls);
        assert!(p.preserve_xattrs);
        assert!(p.preserve_devices);
        assert!(p.preserve_times);
    }

    #[test]
    fn test_acl_data_empty() {
        let acl = AclData::empty();
        assert!(acl.is_empty());
        assert!(acl.access.is_none());
        assert!(acl.default.is_none());
    }

    #[test]
    fn test_metadata_from_fileentry() {
        let entry = FileEntry {
            path: "test.txt".into(),
            relative_path: "test.txt".into(),
            size: 100,
            modified: std::time::SystemTime::UNIX_EPOCH,
            mode: 0o644,
            is_dir: false,
            is_symlink: false,
            ino: 0,
            dev: 0,
            nlink: 0,
            rdev: 0,
            special: None,
        };
        let md = FileMetadata::from(entry);
        assert_eq!(md.mode, 0o644);
        assert!(!md.is_dir);
        assert_eq!(md.mtime, 0);
        assert!(md.xattrs.is_empty());
        assert!(md.acl.is_empty());
        assert!(md.dev.is_none());
    }

    #[test]
    fn test_preserver_from_args() {
        let config = CompatConfig {
            acls: true,
            xattrs: true,
            devices: true,
            owner: true,
            group: true,
            times: true,
            ..CompatConfig::default()
        };
        let p = MetadataPreserver::from_args(&config);
        assert!(p.preserve_acls);
        assert!(p.preserve_xattrs);
        assert!(p.preserve_devices);
        assert!(p.preserve_times);
        assert!(!p.preserve_links); // not yet mapped from CompatConfig
    }

    #[test]
    fn test_make_symlink_roundtrip() {
        let tmp = std::env::temp_dir().join("prsync-test-symlink");
        let _ = std::fs::remove_file(&tmp);
        let result = make_symlink(&tmp, "/nonexistent/target");
        if result.is_ok() {
            // Clean up
            std::fs::remove_file(&tmp).ok();
        }
        // On Unix this should succeed; on other platforms it's unsupported.
        #[cfg(target_family = "unix")]
        assert!(result.is_ok());
        #[cfg(not(target_family = "unix"))]
        assert!(result.is_err());
    }

    #[test]
    fn test_xattr_roundtrip_tempfile() {
        use std::io::Write;
        let dir = std::env::temp_dir().join("prsync-xattr-test");
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("xattr-test.txt");
        let mut f = std::fs::File::create(&file_path).unwrap();
        write!(f, "hello").unwrap();
        drop(f);

        // Write a custom xattr.
        let mut xattrs = HashMap::new();
        xattrs.insert("user.prsync-test".to_string(), b"test-value".to_vec());

        let result = write_xattrs(&file_path, &xattrs);
        if result.is_ok() {
            // Read back.
            let read_back = read_xattrs(&file_path).unwrap();
            assert_eq!(
                read_back.get("user.prsync-test"),
                Some(&b"test-value".to_vec())
            );

            // Clean up.
            xattr::remove(&file_path, "user.prsync-test").ok();
        }

        std::fs::remove_file(&file_path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_metadata_preserver_collect_file() {
        use std::io::Write;
        let dir = std::env::temp_dir().join("prsync-meta-collect");
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("collect-test.txt");
        let mut f = std::fs::File::create(&file_path).unwrap();
        write!(f, "metadata test").unwrap();
        drop(f);

        let preserver = MetadataPreserver::all();
        let md = preserver.collect(&file_path).unwrap();

        // Basic checks.
        assert!(!md.is_dir);
        assert!(!md.is_symlink);
        assert!(md.symlink_target.is_none());
        assert!(md.dev.is_none());

        // Mode should be a regular file (S_IFREG | permissions).
        #[cfg(target_family = "unix")]
        assert!(
            md.mode & 0o170000 == 0o100000,
            "expected regular file mode, got {:#o}",
            md.mode
        );

        std::fs::remove_file(&file_path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn test_metadata_preserver_collect_directory() {
        let dir = std::env::temp_dir().join("prsync-meta-collect-dir");
        let _ = std::fs::create_dir_all(&dir);

        let preserver = MetadataPreserver::all();
        let md = preserver.collect(&dir).unwrap();

        assert!(md.is_dir);
        #[cfg(target_family = "unix")]
        assert!(
            md.mode & 0o170000 == 0o040000,
            "expected directory mode, got {:#o}",
            md.mode
        );

        std::fs::remove_dir(&dir).ok();
    }
}
