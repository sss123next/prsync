//! Checkpoint tracking for resumable file transfers.
//!
//! When a file transfer starts, a checkpoint record is written to
//! `<dest_path>.prsync-checkpoint.json`. This records the expected
//! file size, chunk count, and a timestamp. If the transfer is
//! interrupted, the checkpoint survives. On retry, the receiver
//! can quickly verify that the partial file matches the checkpoint
//! metadata before scanning for received chunks.
//!
//! Checkpoints are deleted on successful transfer completion.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Checkpoint metadata saved alongside a partial transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferCheckpoint {
    /// Expected final file size.
    pub file_size: u64,
    /// Total number of chunks in the manifest.
    pub total_chunks: usize,
    /// Unix timestamp (seconds) when the transfer started.
    pub started_at: u64,
    /// Source trace (host:path or local path) for diagnostics.
    pub source: String,
}

impl TransferCheckpoint {
    /// Create a new checkpoint for a transfer.
    pub fn new(file_size: u64, total_chunks: usize, source: String) -> Self {
        let started_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            file_size,
            total_chunks,
            started_at,
            source,
        }
    }
}

/// Path to the checkpoint file for a given destination file.
fn checkpoint_path(dest: &Path) -> PathBuf {
    let mut p = dest.to_path_buf();
    let name = format!(
        "{}.prsync-checkpoint.json",
        dest.file_name().unwrap_or_default().to_string_lossy()
    );
    p.set_file_name(&name);
    // Put checkpoint in parent dir (or current dir if dest is root)
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            return parent.join(&name);
        }
    }
    PathBuf::from(&name)
}

/// Save a checkpoint file next to the destination.
pub fn save_checkpoint(dest: &Path, checkpoint: &TransferCheckpoint) -> Result<()> {
    let cp_path = checkpoint_path(dest);
    let json = serde_json::to_string_pretty(checkpoint)
        .with_context(|| format!("failed to serialize checkpoint for {}", dest.display()))?;
    std::fs::write(&cp_path, &json)
        .with_context(|| format!("failed to write checkpoint: {}", cp_path.display()))?;
    Ok(())
}

/// Load a checkpoint for a given destination, if one exists.
pub fn load_checkpoint(dest: &Path) -> Result<Option<TransferCheckpoint>> {
    let cp_path = checkpoint_path(dest);
    if !cp_path.exists() {
        return Ok(None);
    }
    let json = std::fs::read_to_string(&cp_path)
        .with_context(|| format!("failed to read checkpoint: {}", cp_path.display()))?;
    let checkpoint: TransferCheckpoint = serde_json::from_str(&json)
        .with_context(|| format!("failed to parse checkpoint: {}", cp_path.display()))?;
    Ok(Some(checkpoint))
}

/// Remove a checkpoint file after successful transfer.
pub fn remove_checkpoint(dest: &Path) -> Result<()> {
    let cp_path = checkpoint_path(dest);
    if cp_path.exists() {
        std::fs::remove_file(&cp_path)
            .with_context(|| format!("failed to remove checkpoint: {}", cp_path.display()))?;
    }
    Ok(())
}

/// Verify that a partial file matches the checkpoint metadata.
///
/// Returns `true` if the file size matches the checkpoint's expected
/// size, or if the file is smaller (partial but consistent).
pub fn verify_checkpoint(dest: &Path, checkpoint: &TransferCheckpoint) -> bool {
    let meta = match std::fs::metadata(dest) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let len = meta.len();
    // File must exist and be no larger than expected
    len <= checkpoint.file_size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_checkpoint_roundtrip() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-cp-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let dest = dir.join("test.bin");
        let cp = TransferCheckpoint::new(1_000_000, 42, "host:/path/to/file".into());

        save_checkpoint(&dest, &cp)?;

        let loaded = load_checkpoint(&dest)?;
        assert!(loaded.is_some(), "checkpoint should exist");
        let loaded = loaded.unwrap();
        assert_eq!(loaded.file_size, 1_000_000);
        assert_eq!(loaded.total_chunks, 42);
        assert_eq!(loaded.source, "host:/path/to/file");

        remove_checkpoint(&dest)?;
        assert!(
            !checkpoint_path(&dest).exists(),
            "checkpoint should be removed"
        );

        Ok(())
    }

    #[test]
    fn test_verify_checkpoint_partial() -> Result<()> {
        let dir = std::env::temp_dir().join("prsync-cp-verify");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let dest = dir.join("partial.bin");
        // Create a 500-byte partial file
        std::fs::write(&dest, vec![0u8; 500])?;

        let cp = TransferCheckpoint::new(1_000_000, 100, "test".into());
        assert!(verify_checkpoint(&dest, &cp), "partial file should verify");

        // If file is larger than expected, verification fails
        std::fs::write(&dest, vec![0u8; 2_000_000])?;
        assert!(
            !verify_checkpoint(&dest, &cp),
            "oversized file should fail verify"
        );

        Ok(())
    }
}
