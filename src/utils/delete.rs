//! `--delete` housekeeping: prune destination entries the sender did not send.

/// Delete files in `root` that are not in `keep`.
///
/// Walks `root` recursively and removes files (and empty directories)
/// whose paths (relative to `root`) are absent from `keep`.
/// Returns the number of deleted files.
pub fn delete_extraneous(
    root: &std::path::Path,
    keep: &std::collections::HashSet<std::path::PathBuf>,
    verbose: bool,
) -> usize {
    let mut count = 0usize;
    if !root.exists() {
        return 0;
    }
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);

        if path.is_dir() {
            // Recurse, then try to remove empty dirs
            count += delete_extraneous(&path, keep, verbose);
            if path.read_dir().is_ok_and(|mut d| d.next().is_none()) {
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
