//! Confines peer-supplied relative paths to the destination root.
//!
//! Every path that arrives on the wire (`FileManifest::path`, `DirBatchEntry`,
//! `TinyEntry`, `HardLink`, `Symlink`, …) is attacker-controlled: the peer
//! chooses it, and the daemon writes files wherever it is handed. Joining such
//! a path onto `dest_root` verbatim lets a peer write, link, or symlink
//! anywhere the daemon process can reach — `../../etc/passwd` escapes the
//! transfer root, and an absolute path replaces it outright because
//! `Path::join` discards the left-hand side when the argument is absolute.
//!
//! [`PathJailer`] keeps both classes out: it rejects traversal textually and
//! refuses parents that resolve outside the root through a symlink the peer
//! planted earlier in the same stream.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use anyhow::{anyhow, Result};

/// Joins peer-supplied relative paths onto a fixed root, refusing escapes.
///
/// Not `Sync`: one jailer per connection, used from that connection's reader
/// loop only.
#[derive(Debug)]
pub struct PathJailer {
    root: PathBuf,
    /// `root` with symlinks and `.`/`..` resolved, for containment checks.
    canon_root: PathBuf,
    /// Parents already proven to resolve inside `canon_root`. Directory
    /// components repeat heavily across a tree, so caching turns the
    /// per-file `realpath` into one `realpath` per directory.
    verified: RefCell<HashSet<PathBuf>>,
}

impl PathJailer {
    /// Builds a jailer for `root`.
    ///
    /// # Errors
    ///
    /// Returns an error if `root` cannot be canonicalised. Callers create the
    /// directory before jailling it, so a failure here means the destination
    /// is unusable rather than that the peer misbehaved.
    pub fn new(root: &Path) -> Result<Self> {
        let canon_root = root
            .canonicalize()
            .map_err(|e| anyhow!("cannot resolve destination root {}: {e}", root.display()))?;
        Ok(Self {
            root: root.to_path_buf(),
            canon_root,
            verified: RefCell::new(HashSet::new()),
        })
    }

    /// Destination root as given to [`Self::new`].
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Maps a peer path to a location inside the root.
    ///
    /// A leading `/` is accepted and treated as root-relative (senders transmit
    /// the paths as the walker produced them), but nothing else absolute or
    /// relative-to-parent is.
    ///
    /// # Errors
    ///
    /// Returns an error when `rel` is empty, contains a NUL byte, is anchored
    /// at the filesystem root (or, on a Windows build, carries a drive prefix),
    /// contains a `..` component, or resolves through a symlink that points
    /// outside the root. A leading `/` is not an error: it denotes the
    /// destination root, which is what the walker's paths are relative to.
    pub fn resolve(&self, rel: &str) -> Result<PathBuf> {
        let cleaned = clean_relative(rel)?;
        let joined = self.root.join(&cleaned);
        self.check_parent(&joined, rel)?;
        Ok(joined)
    }

    /// Rejects a path whose parent escapes through a symlink.
    ///
    /// Textual sanitising is not enough on its own: the peer may first send a
    /// `Symlink` frame creating `dest/out -> /etc` and then a file named
    /// `out/passwd`, which is traversal-free yet lands outside the root once
    /// `std::fs::write` follows the link. Only parents that already exist need
    /// checking — a missing parent is about to be created by us, inside the
    /// (already verified) grandparent chain.
    fn check_parent(&self, joined: &Path, rel: &str) -> Result<()> {
        let Some(parent) = joined.parent() else {
            return Ok(());
        };
        if !parent.exists() {
            return Ok(());
        }
        if self.verified.borrow().contains(parent) {
            return Ok(());
        }
        let canon_parent = parent
            .canonicalize()
            .map_err(|e| anyhow!("cannot resolve parent of {rel}: {e}"))?;
        if !canon_parent.starts_with(&self.canon_root) {
            return Err(anyhow!(
                "refusing {rel}: {} resolves outside destination root {}",
                parent.display(),
                self.canon_root.display()
            ));
        }
        self.verified.borrow_mut().insert(parent.to_path_buf());
        Ok(())
    }
}

/// Validates peer path text and returns it with any leading separators removed.
///
/// `..` is rejected rather than resolved away: a sender that walks a real tree
/// never needs it, so its presence means the peer is probing for traversal.
///
/// # Errors
///
/// See [`PathJailer::resolve`].
pub fn clean_relative(rel: &str) -> Result<PathBuf> {
    if rel.is_empty() {
        return Err(anyhow!("empty path from peer"));
    }
    if rel.contains('\0') {
        return Err(anyhow!("path from peer contains a NUL byte: {rel:?}"));
    }
    let trimmed = rel.trim_start_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err(anyhow!("path from peer has no components: {rel:?}"));
    }
    let path = Path::new(trimmed);
    for comp in path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => {
                return Err(anyhow!(
                    "path from peer escapes the destination root: {rel:?}"
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(anyhow!("path from peer is absolute: {rel:?}"));
            }
        }
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn clean_relative_maps_leading_slash_to_root_relative() {
        assert_eq!(
            clean_relative("/a/b.txt").unwrap(),
            PathBuf::from("a/b.txt")
        );
        assert_eq!(clean_relative("a/b.txt").unwrap(), PathBuf::from("a/b.txt"));
        assert_eq!(clean_relative("./a").unwrap(), PathBuf::from("./a"));
    }

    #[test]
    fn clean_relative_rejects_traversal_and_absolute() {
        for bad in [
            "",
            "/",
            "//",
            "..",
            "../etc/passwd",
            "a/../../b",
            "a/../../b/..",
            "a/../b",
            "a\0b",
        ] {
            assert!(
                clean_relative(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn clean_relative_treats_backslash_as_an_ordinary_character() {
        // This tool runs on Unix, where `\` is legal in a filename: `Path`
        // sees a single component, so neither traversal nor a drive prefix can
        // be spelled with it. `C:\Windows\win.ini` is an ordinary relative
        // name that lands inside the root, not an absolute path.
        assert_eq!(
            clean_relative("a\\..\\b").unwrap(),
            PathBuf::from("a\\..\\b")
        );
        assert_eq!(
            clean_relative("C:\\Windows\\win.ini").unwrap(),
            PathBuf::from("C:\\Windows\\win.ini")
        );
    }

    #[test]
    fn jailer_confines_and_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dest");
        fs::create_dir_all(&root).unwrap();
        let jail = PathJailer::new(&root).unwrap();

        assert_eq!(jail.resolve("sub/file").unwrap(), root.join("sub/file"));
        assert_eq!(jail.resolve("/file").unwrap(), root.join("file"));
        assert!(jail.resolve("../escape").is_err());
    }

    #[test]
    fn jailer_refuses_parents_reached_through_escaping_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dest");
        fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("victim"), b"original").unwrap();

        let jail = PathJailer::new(&root).unwrap();
        // A peer plants an escaping symlink, then writes through it.
        std::os::unix::fs::symlink(&outside, root.join("bridge")).unwrap();

        let err = jail.resolve("bridge/victim").unwrap_err();
        assert!(
            err.to_string().contains("outside destination root"),
            "{err:#}"
        );
        assert_eq!(fs::read(outside.join("victim")).unwrap(), b"original");
    }
}
