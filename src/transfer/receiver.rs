//! Receiving engine — accepts file manifests, compares with local
//! files, requests missing chunks, and reconstructs files.

use anyhow::{Context, Result};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use xattr;

use crate::cli::args::adaptive_target;
use crate::compress::{self, CompressionAlgo, CompressionLevel, Compressor};
use crate::delta::patch::{find_received_chunks, should_resume};
use crate::io::positional::PositionalWriter;
use crate::transfer::proto::codec::{check_frame_len, decode_frame, encode_frame};
use crate::transfer::proto::frame::{FileInfo, Frame};
use crate::transfer::proto::manifest::find_missing_chunks;
use crate::transfer::transport::Transport;
use crate::transfer::workpool::WorkPool;
use crate::utils::progress::FileProgress;

use super::pipeline::SyncStats;

/// Fixed header of a `ChunkData` / `CompressedChunkData` frame on the wire:
/// tag (1) + offset (8) + length (4) + hash (16).
const CHUNK_HEADER_LEN: usize = 29;

/// Size of the per-connection frame buffer that chunk receipts are read into.
/// It grows on demand for a larger frame and is never handed back, so a long
/// transfer pays one allocation rather than one per chunk.
const REUSABLE_FRAME_CAP: usize = 8 * 1024 * 1024 + 64;

/// Receive a single file from the sender over the given transport.
///
/// When `compress` is `true`, incoming `CompressedChunkData` frames
/// are decompressed before writing to disk. Plain `ChunkData` frames
/// are always accepted (backward compatible).
///
/// `progress` — optional per-file progress reporter.
///
/// Protocol flow:
/// 1. Receive `FileManifest` from sender
/// 2. Compare with local file (if exists)
/// 3. Send `ChunkRequest` with hashes of missing chunks
/// 4. Receive `ChunkData` / `CompressedChunkData` frames, write positionally
/// 5. Send `Complete` frame
pub fn receive_file(
    transport: &mut dyn Transport,
    dest: &Path,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
    progress: Option<&FileProgress>,
) -> Result<SyncStats> {
    // 1. Receive FileManifest
    let buf = read_frame(transport)?;
    let (frame, _) = decode_frame(&buf)?;

    let manifest = match frame {
        Frame::FileManifest(info) => info,
        other => {
            anyhow::bail!("expected FileManifest, got: {other}");
        }
    };

    receive_file_from_manifest(
        transport,
        dest,
        &manifest,
        compress,
        compress_algo,
        compress_level,
        progress,
        false,
    )
}

/// Outcome of planning a file receive — used both by the per-file
/// path and the batch protocol path.
pub struct ReceivePlan {
    /// Hashes of chunks that exist on the receiver's local disk.
    pub locally_present: Vec<[u8; 16]>,
    /// Hashes of chunks carried inline in the manifest.
    pub inline_hashes: std::collections::HashSet<[u8; 16]>,
    /// Hashes to request from the sender (excludes inline).
    pub request_hashes: Vec<[u8; 16]>,
    /// Total chunk count from the manifest.
    pub total_chunks: usize,
    /// The destination exists but its mtime differs from the manifest's.
    ///
    /// Callers use this to skip `utimensat` on files that already carry the
    /// right timestamp — the common case on a re-sync, where the syscall would
    /// otherwise run once per file for nothing.
    pub mtime_mismatch: bool,
}

impl ReceivePlan {
    /// True if every chunk is already satisfied (local or inline).
    pub fn all_present(&self) -> bool {
        self.request_hashes.is_empty()
    }
}

/// Compute what's needed for a file receive without sending any
/// frames or doing any I/O (except stat).  Used by both the normal
/// per-file path and the batch protocol path.
pub(crate) fn compute_file_plan(dest: &Path, manifest: &FileInfo) -> Result<ReceivePlan> {
    let full_dest = dest.to_path_buf();
    let total_chunks = manifest.chunks.len();

    // ── Determine which chunks are missing locally ──────────────
    // A file that does not exist has to be written, and writing stamps it with
    // the current time, so its mtime always needs correcting afterwards.
    let mut mtime_mismatch = true;
    let (all_missing_hashes, _received_count) = if full_dest.exists() {
        let meta = full_dest
            .metadata()
            .with_context(|| format!("failed to stat: {}", full_dest.display()))?;
        let local_len = meta.len();
        let local_mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        mtime_mismatch = local_mtime != manifest.mtime;

        if local_len == manifest.size {
            // Fast path: mtime + size match — file is likely identical.
            // Avoid re-chunking and re-hashing the entire local file.
            if !mtime_mismatch {
                // All chunks are present — no transfer needed.
                (Vec::new(), manifest.chunks.len())
            } else {
                // Size matches but mtime differs — full delta comparison.
                // Use the sender's chunk target size (from manifest) so
                // that FastCDC produces identical boundaries for
                // identical content.  Fall back to adaptive_target for
                // manifests without chunk_target (backward compat).
                let target_size = if manifest.chunk_target > 0 {
                    manifest.chunk_target as u64
                } else {
                    adaptive_target(manifest.size)
                };
                let local_manifest =
                    super::proto::manifest::build_file_manifest(&full_dest, target_size)?;
                let missing = find_missing_chunks(manifest, &local_manifest);
                let n_missing = missing.len();
                (missing, manifest.chunks.len() - n_missing)
            }
        } else if should_resume(local_len, manifest.size) {
            // Partial file — verify checkpoint then scan
            if let Ok(Some(cp)) = super::checkpoint::load_checkpoint(&full_dest) {
                if !super::checkpoint::verify_checkpoint(&full_dest, &cp) {
                    let _all: Vec<_> = manifest.chunks.iter().map(|c| c.hash).collect();
                    anyhow::bail!(
                        "checkpoint mismatch for {}, size {} vs expected {}",
                        full_dest.display(),
                        local_len,
                        cp.file_size,
                    );
                }
            }
            let received = find_received_chunks(&full_dest, &manifest.chunks)
                .with_context(|| format!("resume scan failed: {}", full_dest.display()))?;
            let received_set: std::collections::HashSet<[u8; 16]> =
                received.iter().cloned().collect();
            let missing: Vec<_> = manifest
                .chunks
                .iter()
                .filter(|c| !received_set.contains(&c.hash))
                .map(|c| c.hash)
                .collect();
            (missing, received.len())
        } else {
            let all: Vec<_> = manifest.chunks.iter().map(|c| c.hash).collect();
            (all, 0)
        }
    } else {
        let all: Vec<_> = manifest.chunks.iter().map(|c| c.hash).collect();
        (all, 0)
    };

    // ── Separate inline data ───────────────────────────────────
    let inline_hashes: std::collections::HashSet<[u8; 16]> = manifest
        .chunks
        .iter()
        .filter_map(|c| c.data.as_ref().map(|_| c.hash))
        .collect();

    let request_hashes: Vec<_> = all_missing_hashes
        .iter()
        .filter(|&h| !inline_hashes.contains(h))
        .copied()
        .collect();

    let locally_present: Vec<_> = manifest
        .chunks
        .iter()
        .map(|c| c.hash)
        .filter(|h| !all_missing_hashes.contains(h) || inline_hashes.contains(h))
        .collect();

    Ok(ReceivePlan {
        locally_present,
        inline_hashes,
        request_hashes,
        total_chunks,
        mtime_mismatch,
    })
}

/// Sets a file's mtime, reporting rather than swallowing a failure.
///
/// A timestamp we failed to write is not cosmetic: the next sync decides
/// "already identical" from mtime + size, so a stale mtime either forces a
/// pointless re-chunk or, worse, hides a real difference.
pub(crate) fn apply_mtime(path: &Path, mtime_secs: u64) {
    if let Err(e) = set_file_mtime(path, mtime_secs) {
        eprintln!(
            "prsync: warning: failed to set mtime on {}: {e}",
            path.display()
        );
    }
}

/// Applies the manifest's permission bits to a file whose content was
/// just written.  A freshly created file carries the process umask, not
/// the source's mode; a rewritten one keeps the old mode even when the
/// source permissions changed.
///
/// `mode` 0 means the sender did not report permissions (legacy) — the
/// file is then left untouched.
pub(crate) fn apply_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perm = mode & 0o7777;
        if perm != 0 {
            if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(perm)) {
                eprintln!(
                    "prsync: warning: failed to set mode on {}: {e}",
                    path.display()
                );
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

/// Receive a file given a pre-decoded manifest.
///
/// When `batch_mode` is `true`, the initial ChunkRequest (or early
/// Complete for already-present data) is *not* sent — the caller
/// already included it in a [`Frame::BatchFileResponse`].  The final
/// Complete is still sent after all chunks are received.
///
/// # Resumability
///
/// If the destination file already exists (even if partially),
/// the receiver scans existing data to find fully-received chunks
/// and requests only the truly missing ones from the sender.
// One argument over the limit; every value is already threaded through the
// chunk-transfer helpers below.
#[expect(clippy::too_many_arguments)]
pub fn receive_file_from_manifest(
    transport: &mut dyn Transport,
    dest: &Path,
    manifest: &FileInfo,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
    progress: Option<&FileProgress>,
    batch_mode: bool,
) -> Result<SyncStats> {
    let full_dest = dest.to_path_buf();

    // ── Plan: compute what's missing ────────────────────────────
    let plan = compute_file_plan(&full_dest, manifest)?;
    let missing_hashes = plan.request_hashes; // hashes we still need from sender
    let inline_hashes = plan.inline_hashes;
    let has_inline_data = !inline_hashes.is_empty();

    // Create parent directories (needed regardless of inline data)
    if let Some(parent) = full_dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir: {}", parent.display()))?;
    }

    if has_inline_data {
        // Open/create file and write inline chunks now
        let writer = if full_dest.exists() {
            let meta = full_dest.metadata()?;
            if meta.len() < manifest.size {
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .read(true)
                    .open(&full_dest)
                    .with_context(|| format!("failed to open partial: {}", full_dest.display()))?;
                file.set_len(manifest.size).with_context(|| {
                    format!("failed to extend partial file: {}", full_dest.display())
                })?;
                PositionalWriter::from_file(file, full_dest.display().to_string())?
            } else {
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&full_dest)
                    .with_context(|| format!("failed to open: {}", full_dest.display()))?;
                PositionalWriter::from_file(file, full_dest.display().to_string())?
            }
        } else {
            PositionalWriter::new(&full_dest, manifest.size)?
        };

        let mut bytes_sent: u64 = 0;
        for chunk in &manifest.chunks {
            if let Some(ref data) = chunk.data {
                writer
                    .write_at_pwrite(chunk.offset, data)
                    .with_context(|| {
                        format!("failed to write inline data at offset {}", chunk.offset)
                    })?;
                bytes_sent += data.len() as u64;
                if let Some(p) = progress {
                    p.update(data.len() as u64);
                }
            }
        }
        // Writer is dropped here, flushing/closing the file

        // If all chunks are satisfied (locally + inline), we're done.
        if missing_hashes.is_empty() {
            if !batch_mode {
                // Non-batch: send Complete to acknowledge
                let complete = Frame::Complete { status: 0 };
                let encoded = encode_frame(&complete)?;
                transport.write_all(&encoded)?;
                transport.flush()?;
            } // else: batch mode — Complete was already in BatchFileResponse

            // Inline data was just written, which stamped the file with the
            // current time — restore the source mtime and mode.
            apply_mtime(&full_dest, manifest.mtime);
            apply_mode(&full_dest, manifest.mode);

            return Ok(SyncStats {
                total_chunks: manifest.chunks.len(),
                missing_chunks: 0,
                bytes_sent,
                total_bytes: manifest.size,
            });
        }
        // Some chunks still need to be transferred — fall through
        // to the normal chunk-receive path below.
    }

    // ── Send request (skipped in batch mode — already in response) ─
    if !batch_mode {
        let request_frame = Frame::ChunkRequest {
            chunk_hashes: missing_hashes.clone(),
        };
        let encoded = encode_frame(&request_frame)?;
        transport.write_all(&encoded)?;
        transport.flush()?;

        if missing_hashes.is_empty() {
            // All chunks already present — nothing to transfer
            let complete = Frame::Complete { status: 0 };
            let encoded = encode_frame(&complete)?;
            transport.write_all(&encoded)?;
            transport.flush()?;

            // Fix mtime so subsequent syncs can skip via mtime+size.  Nothing
            // was written on this path, so only pay for the syscall when the
            // timestamp really is wrong.
            if plan.mtime_mismatch {
                apply_mtime(&full_dest, manifest.mtime);
            }

            return Ok(SyncStats {
                total_chunks: manifest.chunks.len(),
                missing_chunks: 0,
                bytes_sent: 0,
                total_bytes: manifest.size,
            });
        }
    } else if missing_hashes.is_empty() {
        // Batch mode, all present — nothing to do.
        // However, for 0-byte files (no chunks) that don't exist
        // on disk, create the empty file.
        if full_dest.is_dir() {
            // Should not happen, but skip to avoid errors
        } else if !full_dest.exists() && manifest.size == 0 {
            if let Some(parent) = full_dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create dir: {}", parent.display()))?;
            }
            std::fs::write(&full_dest, [])
                .with_context(|| format!("failed to create empty file: {}", full_dest.display()))?;
        }
        let mut created_now = false;
        if full_dest.is_dir() {
            // Should not happen, but skip to avoid errors
        } else if !full_dest.exists() && manifest.size == 0 {
            if let Some(parent) = full_dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create dir: {}", parent.display()))?;
            }
            std::fs::write(&full_dest, [])
                .with_context(|| format!("failed to create empty file: {}", full_dest.display()))?;
            created_now = true;
        }
        // Fix mtime so subsequent syncs can skip via mtime+size.  A file we
        // just created carries the current time and always needs it; a file we
        // left alone only when it is actually off.
        if created_now || plan.mtime_mismatch {
            apply_mtime(&full_dest, manifest.mtime);
        }

        return Ok(SyncStats {
            total_chunks: manifest.chunks.len(),
            missing_chunks: 0,
            bytes_sent: 0,
            total_bytes: manifest.size,
        });
    }

    // Save a checkpoint to track this transfer's progress
    let checkpoint = super::checkpoint::TransferCheckpoint::new(
        manifest.size,
        manifest.chunks.len(),
        manifest.path.clone(),
    );
    super::checkpoint::save_checkpoint(&full_dest, &checkpoint)
        .with_context(|| format!("failed to save checkpoint for {}", full_dest.display()))?;

    // Open (or create) the destination file with appropriate strategy
    // (if not already opened for inline data above)
    let mut writer = if has_inline_data {
        // File was already opened for inline data — reopen for remaining chunks
        let meta = full_dest.metadata()?;
        if meta.len() < manifest.size {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .read(true)
                .open(&full_dest)
                .with_context(|| format!("failed to reopen partial: {}", full_dest.display()))?;
            file.set_len(manifest.size).with_context(|| {
                format!("failed to extend partial file: {}", full_dest.display())
            })?;
            PositionalWriter::from_file(file, full_dest.display().to_string())?
        } else {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&full_dest)
                .with_context(|| format!("failed to reopen: {}", full_dest.display()))?;
            PositionalWriter::from_file(file, full_dest.display().to_string())?
        }
    } else if full_dest.exists() {
        let meta = full_dest.metadata()?;
        if meta.len() < manifest.size {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .read(true)
                .open(&full_dest)
                .with_context(|| format!("failed to open partial: {}", full_dest.display()))?;
            file.set_len(manifest.size).with_context(|| {
                format!("failed to extend partial file: {}", full_dest.display())
            })?;
            PositionalWriter::from_file(file, full_dest.display().to_string())?
        } else {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&full_dest)
                .with_context(|| format!("failed to open: {}", full_dest.display()))?;
            PositionalWriter::from_file(file, full_dest.display().to_string())?
        }
    } else {
        // New file — create and pre-allocate
        PositionalWriter::new(&full_dest, manifest.size)?
    };

    // Create compressor if compression is enabled
    let compressor: Option<Box<dyn Compressor>> = if compress {
        Some(compress::create_compressor(
            compress_algo,
            CompressionLevel::clamp(compress_algo, compress_level),
        ))
    } else {
        None
    };

    let mut bytes_sent: u64 = 0;
    let mut remaining = missing_hashes.len();

    // Reusable frame buffer for receiving chunk frames — avoids per-chunk
    // mmap+alloc overhead.  Allocated and zeroed once here and refilled in
    // place; `frame_len` bytes of the front are the live frame each iteration.
    let mut recv_buf = vec![0u8; REUSABLE_FRAME_CAP]; // 8 MiB + header

    while remaining > 0 {
        // Read 4-byte length prefix
        let mut len_buf = [0u8; 4];
        transport
            .read_exact(&mut len_buf)
            .context("failed to read frame length")?;
        let frame_len = check_frame_len(u32::from_le_bytes(len_buf) as usize)?;

        // Read frame payload (tag + payload) into the reusable buffer.
        if frame_len > recv_buf.len() {
            recv_buf.resize(frame_len, 0);
        }
        transport
            .read_exact(&mut recv_buf[..frame_len])
            .context("failed to read frame payload")?;
        let buf: &[u8] = &recv_buf[..frame_len];
        let tag = buf[0];
        match tag {
            0x04 => {
                // ChunkData: [tag:1][offset:8][length:4][hash:16][data…]
                if frame_len < CHUNK_HEADER_LEN {
                    anyhow::bail!(
                        "truncated ChunkData frame: {frame_len} bytes, need {CHUNK_HEADER_LEN}"
                    );
                }
                let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                let data = &buf[CHUNK_HEADER_LEN..];
                writer.write_at(offset, data).with_context(|| {
                    format!(
                        "failed to write at offset {offset} in {}",
                        full_dest.display()
                    )
                })?;
                bytes_sent += data.len() as u64;
                remaining -= 1;
                if let Some(p) = progress {
                    p.update(data.len() as u64);
                }
            }
            0x12 => {
                // CompressedChunkData: same header layout, data = compressed
                if frame_len < CHUNK_HEADER_LEN {
                    anyhow::bail!(
                        "truncated CompressedChunkData frame: {frame_len} bytes, \
                         need {CHUNK_HEADER_LEN}"
                    );
                }
                let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                let uncompressed_length = u32::from_le_bytes(buf[9..13].try_into().unwrap());
                let compressed = &buf[CHUNK_HEADER_LEN..];
                let decompressed = compressor
                    .as_ref()
                    .context("received compressed data but compressor not configured")?
                    .decompress(compressed)
                    .with_context(|| {
                        format!(
                            "decompression failed at offset {offset} in {}",
                            full_dest.display()
                        )
                    })?;
                if decompressed.len() != uncompressed_length as usize {
                    anyhow::bail!(
                        "decompressed size mismatch at offset {offset}: \
                         expected {uncompressed_length}, got {}",
                        decompressed.len(),
                    );
                }
                writer.write_at(offset, &decompressed).with_context(|| {
                    format!(
                        "failed to write at offset {offset} in {}",
                        full_dest.display()
                    )
                })?;
                bytes_sent += compressed.len() as u64;
                remaining -= 1;
                if let Some(p) = progress {
                    p.update(uncompressed_length as u64);
                }
            }
            _ => {
                // Fall back to full decode for non-chunk frames.  The buffer
                // holds tag + payload only, so put the length prefix back
                // before handing it to the codec.
                let mut full = Vec::with_capacity(4 + frame_len);
                full.extend_from_slice(&(frame_len as u32).to_le_bytes());
                full.extend_from_slice(buf);
                let (chunk_frame, _) = crate::transfer::proto::codec::decode_frame(&full)?;
                match chunk_frame {
                    Frame::Error { code, message } => {
                        anyhow::bail!("sender error {code}: {message}");
                    }
                    other => {
                        anyhow::bail!("expected ChunkData or CompressedChunkData, got: {other}");
                    }
                }
            }
        }
    }

    writer
        .finalize()
        .with_context(|| format!("failed to fsync: {}", full_dest.display()))?;

    // Apply extended attributes from the manifest (best-effort).
    if !manifest.xattrs.is_empty() {
        for (name, value) in &manifest.xattrs {
            if let Err(e) = xattr::set(&full_dest, name, value) {
                // System attrs (security.*, system.*) may require privileges;
                // skip silently rather than fail the whole transfer.
                if name.starts_with("security.") || name.starts_with("system.") {
                    continue;
                }
                eprintln!(
                    "prsync: warning: failed to set xattr {name} on {}: {e}",
                    full_dest.display()
                );
            }
        }
    }

    // Transfer succeeded — remove progress checkpoint
    super::checkpoint::remove_checkpoint(&full_dest)
        .with_context(|| format!("failed to remove checkpoint for {}", full_dest.display()))?;

    // Preserve source mtime on the destination file so subsequent
    // syncs can skip it via mtime+size comparison.  The chunks above
    // rewrote the file, so its timestamp is the current time.
    apply_mtime(&full_dest, manifest.mtime);
    apply_mode(&full_dest, manifest.mode);

    // Send Complete
    let complete = Frame::Complete { status: 0 };
    let encoded = encode_frame(&complete)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    Ok(SyncStats {
        total_chunks: manifest.chunks.len(),
        missing_chunks: missing_hashes.len(),
        bytes_sent,
        total_bytes: manifest.size,
    })
}

/// Set a file's modification time (mtime) from a Unix epoch seconds value.
///
/// Crate-internal: callers outside this module go through [`apply_mtime`],
/// which owns the warning policy.
#[cfg(unix)]
fn set_file_mtime(path: &Path, mtime_secs: u64) -> std::io::Result<()> {
    let secs = mtime_secs as i64;
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: secs,
            tv_nsec: 0,
        },
    ];
    let path_c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
    let ret = unsafe { libc::utimensat(libc::AT_FDCWD, path_c.as_ptr(), times.as_ptr(), 0) };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn set_file_mtime(_path: &Path, _mtime_secs: u64) -> std::io::Result<()> {
    Ok(())
}

/// Receive a file using multiple parallel transport streams.
///
/// `transports[0]` is the **control** stream (manifest, request,
/// completion).  The remaining transports receive chunk data in
/// parallel on separate OS threads.
///
/// Each data thread reads chunk frames from its transport and writes
/// them to the destination file via `write_at_pwrite` (thread-safe,
/// no seek race).  Decompression (if `compress` is enabled) happens
/// in the respective thread.
///
/// After all data threads finish, the control stream sends `Complete`.
pub fn receive_file_parallel(
    mut transports: Vec<Box<dyn Transport>>,
    dest: &Path,
    manifest: &FileInfo,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
) -> Result<SyncStats> {
    if transports.is_empty() {
        anyhow::bail!("at least one transport required");
    }

    let full_dest = dest.to_path_buf();
    let total_chunks = manifest.chunks.len();

    // Split into control (index 0) and data (rest)
    let mut control = transports.remove(0);
    let data_transports = transports;

    // We need the missing hashes from the receiver logic, but here we're
    // on the receiving side already — the manifest tells us all chunks.
    // The sender already filtered via ChunkRequest, so all chunks sent
    // on data streams are meant to be written.
    // We expect exactly `manifest.chunks.len()` chunks across all streams.

    // Send Hello on control if needed (parallel protocol)
    // The control stream already has Hello handled by the caller
    // (receive_file calls receive_file_from_manifest which skips Hello).

    // Create parent directories
    if let Some(parent) = full_dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir: {}", parent.display()))?;
    }

    // Open (or create) the destination file — mut not needed,
    // writer is immediately wrapped in Arc and moved.
    let writer = if full_dest.exists() {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&full_dest)
            .with_context(|| format!("failed to open: {}", full_dest.display()))?;
        file.set_len(manifest.size)
            .with_context(|| format!("failed to set length: {}", full_dest.display()))?;
        PositionalWriter::from_file(file, full_dest.display().to_string())?
    } else {
        PositionalWriter::new(&full_dest, manifest.size)?
    };

    // Create shared decompressor if compression is enabled.
    // Not wrapped in Arc — see comment below for why.
    let compressor: Option<Box<dyn Compressor + Sync>> = if compress {
        Some(compress::create_compressor(
            compress_algo,
            CompressionLevel::clamp(compress_algo, compress_level),
        ))
    } else {
        None
    };
    // The compressor is used by connection threads (via & reference in scope)
    // for the inline no-compress path.  Pool tasks create their own compressor
    // (stateless, cheap to construct) to avoid lifetime / Sized issues with
    // `Arc<dyn Compressor>`.

    // ── Work pool for CPU-bound decompression ──────────────────
    let num_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let pool = WorkPool::new(num_workers);
    let pool_ref = &pool;
    // ─────────────────────────────────────────────────────────────

    // Shared byte counter + pending-task counter
    let bytes_sent = Arc::new(AtomicU64::new(0));
    let pending = Arc::new(AtomicUsize::new(0));

    // Wrap writer in Arc so pool tasks can access it with 'static lifetime.
    // `write_at_pwrite(&self)` is thread-safe (pwrite64 syscall).
    let writer = Arc::new(writer);

    // ── Parallel receive via thread::scope ──────────────────────
    // Each data transport runs on its own OS thread.  Shared resources
    // (`writer`, `compressor`, `dest_path`) are borrowed via Arc or
    // references (Copy in move closures).
    let num_data = data_transports.len();
    let dest_str = full_dest.display().to_string();
    let dest_ref = &dest_str; // &String — Copy in move closure
    let results: Vec<Result<usize>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(num_data);
        for mut transport in data_transports {
            let bytes_ref = Arc::clone(&bytes_sent);
            let pending_ref = Arc::clone(&pending);
            let writer_arc = Arc::clone(&writer);
            // Only borrow compressor for the no-compress path in this thread
            let _comp_ref = &compressor;
            let handle = s.spawn(move || {
                let mut count = 0usize;
                let mut recv_buf = vec![0u8; REUSABLE_FRAME_CAP];
                // Read frames until EOF
                loop {
                    // Read 4-byte length prefix
                    let mut len_buf = [0u8; 4];
                    let read_result = transport.read_exact(&mut len_buf);
                    match read_result {
                        Ok(()) => {}
                        Err(ref e)
                            if e.kind() == std::io::ErrorKind::UnexpectedEof
                                || e.kind() == std::io::ErrorKind::ConnectionReset =>
                        {
                            break;
                        }
                        Err(e) => {
                            return Err(anyhow::anyhow!("failed to read frame length: {e}"));
                        }
                    }
                    let frame_len = match check_frame_len(u32::from_le_bytes(len_buf) as usize) {
                        Ok(len) => len,
                        Err(e) => return Err(e.context("bad frame length from peer")),
                    };

                    // Read frame payload into the reusable buffer.
                    if frame_len > recv_buf.len() {
                        recv_buf.resize(frame_len, 0);
                    }
                    if let Err(e) = transport.read_exact(&mut recv_buf[..frame_len]) {
                        return Err(anyhow::anyhow!("failed to read frame payload: {e}"));
                    }
                    let buf: &[u8] = &recv_buf[..frame_len];

                    let tag = buf[0];
                    match tag {
                        0x04 => {
                            // Uncompressed: write directly (fast path)
                            if frame_len < CHUNK_HEADER_LEN {
                                anyhow::bail!(
                                    "truncated ChunkData frame: {frame_len} bytes, \
                                     need {CHUNK_HEADER_LEN}"
                                );
                            }
                            let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                            let data = &buf[CHUNK_HEADER_LEN..];
                            writer_arc.write_at_pwrite(offset, data).with_context(|| {
                                format!("pwrite failed at offset {offset} in {dest_ref}")
                            })?;
                            bytes_ref.fetch_add(data.len() as u64, Ordering::Relaxed);
                            count += 1;
                        }
                        0x12 => {
                            // Compressed: offload decompress + write to work pool.
                            // Compressor is stateless and cheap to create per task.
                            if frame_len < CHUNK_HEADER_LEN {
                                anyhow::bail!(
                                    "truncated CompressedChunkData frame: {frame_len} bytes, \
                                     need {CHUNK_HEADER_LEN}"
                                );
                            }
                            let offset = u64::from_le_bytes(buf[1..9].try_into().unwrap());
                            let uncompressed_length =
                                u32::from_le_bytes(buf[9..13].try_into().unwrap());
                            // Copy compressed data into owned Vec for 'static lifetime
                            let compressed = buf[CHUNK_HEADER_LEN..].to_vec();
                            let compressed_len = compressed.len();
                            let w = Arc::clone(&writer_arc);
                            let p = Arc::clone(&pending_ref);
                            let algo = compress_algo;
                            let level = compress_level;

                            p.fetch_add(1, Ordering::Release);
                            pool_ref
                                .execute_async(move || {
                                    let comp = compress::create_compressor(
                                        algo,
                                        CompressionLevel::clamp(algo, level),
                                    );
                                    let decompressed = match comp.decompress(&compressed) {
                                        Some(d) => d,
                                        None => {
                                            eprintln!("decompression failed at offset {offset}");
                                            p.fetch_sub(1, Ordering::Release);
                                            return;
                                        }
                                    };
                                    if decompressed.len() != uncompressed_length as usize {
                                        eprintln!(
                                            "decompressed size mismatch at offset {offset}: \
                                             expected {uncompressed_length}, got {}",
                                            decompressed.len(),
                                        );
                                        p.fetch_sub(1, Ordering::Release);
                                        return;
                                    }
                                    if let Err(e) = w.write_at_pwrite(offset, &decompressed) {
                                        eprintln!("pwrite failed at offset {offset}: {e}");
                                    }
                                    p.fetch_sub(1, Ordering::Release);
                                })
                                .context("decompress pool submit failed")?;
                            bytes_ref.fetch_add(compressed_len as u64, Ordering::Relaxed);
                            count += 1;
                        }
                        _ => {
                            anyhow::bail!("unexpected frame tag: 0x{tag:02x}");
                        }
                    }
                }
                Ok::<_, anyhow::Error>(count)
            });
            handles.push(handle);
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    // Check for errors in reader threads
    let mut total_chunks_received = 0usize;
    for r in &results {
        let count = r.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
        total_chunks_received += count;
    }

    // Wait for all in-flight decompress tasks to complete
    while pending.load(Ordering::Acquire) > 0 {
        std::thread::yield_now();
    }

    if total_chunks_received != total_chunks {
        anyhow::bail!(
            "received {} of {} chunks — some chunks missing",
            total_chunks_received,
            total_chunks,
        );
    }

    // Recover the PositionalWriter from Arc for finalize.
    // All pool tasks have completed (pending == 0), so only our Arc ref remains.
    Arc::into_inner(writer)
        .expect("all pool tasks completed")
        .finalize()
        .with_context(|| format!("failed to fsync: {}", full_dest.display()))?;

    // Preserve source mtime on the destination file; the parallel receive
    // above rewrote it, so its timestamp is the current time.
    apply_mtime(&full_dest, manifest.mtime);
    apply_mode(&full_dest, manifest.mode);

    // Send Complete on control stream
    let complete = Frame::Complete { status: 0 };
    let encoded = encode_frame(&complete)?;
    control.write_all(&encoded)?;
    control.flush()?;

    let total_bytes = bytes_sent.load(Ordering::Relaxed);

    Ok(SyncStats {
        total_chunks,
        missing_chunks: total_chunks,
        bytes_sent: total_bytes,
        total_bytes: manifest.size,
    })
}

/// Read a complete frame from a transport.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    crate::transfer::proto::codec::read_frame(transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compress::CompressionAlgo;
    use crate::transfer::proto::codec as proto_codec;
    use crate::transfer::proto::frame::Frame;
    use crate::transfer::sender::send_file_parallel;
    use crate::transfer::transport::tcp::TcpTransport;
    use crate::transfer::transport::{ConnType, TransportConfig};
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Integration test: parallel TCP loopback with send_file_parallel
    /// and receive_file_paired.
    ///
    /// Protocol:
    /// - Server binds TCP, accepts 2 connections (control + data)
    /// - Server reads Hello on data, FileManifest on control,
    ///   sends ChunkRequest, then calls receive_file_parallel
    /// - Client calls send_file_parallel with 2 connections
    #[test]
    fn test_parallel_tcp_receive() {
        let _ = rustls::crypto::ring::default_provider().install_default();

        let dir = std::env::temp_dir().join("prsync-recv-parallel-test");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");

        // Deterministic pseudo-random data without periodicity < chunk size
        let data: Vec<u8> = (0..512u64 * 1024)
            .map(|i| (i.wrapping_mul(0x9e3779b97f4a7c15) >> 40) as u8)
            .collect();
        std::fs::write(&src, &data).unwrap();

        let (ready_tx, ready_rx) = mpsc::channel();

        let dst_clone = dst.clone();
        let server = std::thread::spawn(move || {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().unwrap().port();
            ready_tx.send(port).expect("send port");

            // Accept 2 connections: s1 = control, s2 = data
            let (s1, _) = listener.accept().expect("accept1");
            let (s2, _) = listener.accept().expect("accept2");
            s1.set_nodelay(true).ok();
            s2.set_nodelay(true).ok();
            let mut t1 = TcpTransport::from_stream(s1);
            let mut t2 = TcpTransport::from_stream(s2);

            // Data stream: read Hello
            let hbuf = proto_codec::read_frame(&mut t2).expect("read hello");
            let (hf, _) = proto_codec::decode_frame(&hbuf).expect("decode hello");
            assert!(matches!(hf, Frame::Hello { .. }));

            // Control: read FileManifest
            let mbuf = proto_codec::read_frame(&mut t1).expect("read manifest");
            let (mf, _) = proto_codec::decode_frame(&mbuf).expect("decode manifest");
            let manifest = match mf {
                Frame::FileManifest(info) => info,
                other => panic!("expected FileManifest, got {other}"),
            };

            // Control: send ChunkRequest for all hashes
            let hashes: Vec<[u8; 16]> = manifest.chunks.iter().map(|c| c.hash).collect();
            let req = Frame::ChunkRequest {
                chunk_hashes: hashes,
            };
            let re = proto_codec::encode_frame(&req).expect("encode req");
            t1.write_all(&re).expect("write req");
            t1.flush().expect("flush req");

            // Hand over both transports to receive_file_parallel
            let transports: Vec<Box<dyn Transport>> = vec![Box::new(t1), Box::new(t2)];
            let stats = receive_file_parallel(
                transports,
                &dst_clone,
                &manifest,
                false,
                CompressionAlgo::Lz4,
                1,
            )
            .expect("receive_file_parallel");
            assert_eq!(stats.total_chunks, stats.missing_chunks);
            assert!(stats.bytes_sent > 0);
        });

        let port = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("port");
        std::thread::sleep(Duration::from_millis(50));

        let config = TransportConfig {
            host: "127.0.0.1".to_string(),
            port,
            conn_type: ConnType::Tcp,
            expected_fingerprint: None,
            timeout_secs: 30,
            socket_buffer_size: 0,
            num_connections: 2,
            quic_config: None,
        };

        let stats = send_file_parallel(&config, &src, 64 * 1024, 2, false, CompressionAlgo::Lz4, 1)
            .expect("send_file_parallel");
        assert!(stats.bytes_sent > 0);
        assert_eq!(stats.total_chunks, stats.missing_chunks);

        server.join().expect("server join");

        let received = std::fs::read(&dst).expect("read dest");
        assert_eq!(received, data, "data mismatch");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
