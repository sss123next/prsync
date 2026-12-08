//! `--delete` housekeeping: prune destination entries the sender did not send.

/// Delete files in `root` that are not in `keep`.
///
/// Walks `root` recursively and removes files (and empty directories)
/// whose paths — always relative to `root`, never to an intermediate
/// recursion level — are absent from `keep`.  Returns the number of
/// deleted files.
pub fn delete_extraneous(
    root: &std::path::Path,
    keep: &std::collections::HashSet<std::path::PathBuf>,
    verbose: bool,
) -> usize {
    if !root.exists() {
        return 0;
    }
    prune(root, root, keep, verbose)
}

/// Recursive worker.  `base` is the scan root every `keep` entry is
/// relative to; comparing against a per-directory relative path would
/// match nothing below the first level and delete whole kept subtrees.
fn prune(
    base: &std::path::Path,
    dir: &std::path::Path,
    keep: &std::collections::HashSet<std::path::PathBuf>,
    verbose: bool,
) -> usize {
    let mut count = 0usize;
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(base).unwrap_or(&path);

        if path.is_dir() {
            // Recurse, then try to remove empty dirs — unless the sender
            // listed the directory itself (empty directories are real
            // sync content, not leftovers).
            count += prune(base, &path, keep, verbose);
            if path.read_dir().is_ok_and(|mut d| d.next().is_none())
                && !keep.contains(&path)
                && !keep.contains(rel)
            {
                std::fs::remove_dir(&path).ok();
                if verbose {
                    eprintln!("  deleting   {}", rel.display());
                }
            }
        } else if !keep.contains(&path) && !keep.contains(rel) {
            // Try matching both full path and relative path
            if std::fs::remove_file(&path).is_ok() {
                count += 1;
                if verbose {
                    eprintln!("  deleting   {}", rel.display());
                }
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep(paths: &[&str]) -> std::collections::HashSet<std::path::PathBuf> {
        paths.iter().map(std::path::PathBuf::from).collect()
    }

    #[test]
    fn nested_kept_files_survive_and_strays_go() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        std::fs::write(root.join("sub/kept.txt"), b"k").unwrap();
        std::fs::write(root.join("sub/deep/kept.txt"), b"k").unwrap();
        std::fs::write(root.join("sub/stray.txt"), b"s").unwrap();
        std::fs::write(root.join("sub/deep/stray.txt"), b"s").unwrap();

        let deleted = delete_extraneous(root, &keep(&["sub/kept.txt", "sub/deep/kept.txt"]), false);

        assert_eq!(deleted, 2);
        assert!(root.join("sub/kept.txt").exists());
        assert!(root.join("sub/deep/kept.txt").exists());
        assert!(!root.join("sub/stray.txt").exists());
        assert!(!root.join("sub/deep/stray.txt").exists());
    }

    #[test]
    fn empty_dirs_follow_the_senders_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Listed by the sender and empty on disk: must survive.
        std::fs::create_dir(root.join("listed")).unwrap();
        // Not listed: an empty one goes; a populated one loses its files
        // and then the husk goes too.
        std::fs::create_dir(root.join("stray_empty")).unwrap();
        std::fs::create_dir(root.join("stray_full")).unwrap();
        std::fs::write(root.join("stray_full/x.txt"), b"x").unwrap();

        delete_extraneous(root, &keep(&["listed"]), false);

        assert!(root.join("listed").is_dir());
        assert!(!root.join("stray_empty").exists());
        assert!(!root.join("stray_full").exists());
    }
}
