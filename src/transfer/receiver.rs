//! Receiving engine — accepts file manifests, compares with local
//! files, requests missing chunks, and reconstructs files.

use std::path::Path;

use anyhow::{Context, Result};

use crate::cli::args::adaptive_target;
use crate::io::positional::PositionalWriter;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::{FileInfo, Frame};
use crate::transfer::proto::manifest::find_missing_chunks;
use crate::transfer::transport::Transport;

use super::pipeline::SyncStats;

/// Receive a single file from the sender over the given transport.
///
/// Protocol flow:
/// 1. Receive `FileManifest` from sender
/// 2. Compare with local file (if exists)
/// 3. Send `ChunkRequest` with hashes of missing chunks
/// 4. Receive `ChunkData` frames, write positionally
/// 5. Send `Complete` frame
pub fn receive_file(
    transport: &mut dyn Transport,
    dest: &Path,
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

    receive_file_from_manifest(transport, dest, &manifest)
}

/// Receive a file given a pre-decoded manifest.
///
/// This is used by the daemon (which receives the manifest directly
/// from the frame stream) and by the pull-mode client.
pub fn receive_file_from_manifest(
    transport: &mut dyn Transport,
    dest: &Path,
    manifest: &FileInfo,
) -> Result<SyncStats> {
    let full_dest = dest.to_path_buf();

    // Check if destination exists with matching size
    let missing_hashes = if full_dest.exists() && full_dest.metadata().map_or(false, |m| m.len() == manifest.size) {
        // Build local manifest and compare
        let target_size = adaptive_target(manifest.size);
        let local_manifest = super::proto::manifest::build_file_manifest(&full_dest, target_size)?;
        find_missing_chunks(manifest, &local_manifest)
    } else {
        // File doesn't exist or size differs — all chunks missing
        manifest.chunks.iter().map(|c| c.hash).collect()
    };

    // Send ChunkRequest
    let request_frame = Frame::ChunkRequest {
        chunk_hashes: missing_hashes.clone(),
    };
    let encoded = encode_frame(&request_frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    if missing_hashes.is_empty() {
        // All chunks present — send Complete
        let complete = Frame::Complete { status: 0 };
        let encoded = encode_frame(&complete)?;
        transport.write_all(&encoded)?;
        transport.flush()?;

        return Ok(SyncStats {
            total_chunks: manifest.chunks.len(),
            missing_chunks: 0,
            bytes_sent: 0,
            total_bytes: manifest.size,
        });
    }

    // Create parent directories
    if let Some(parent) = full_dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir: {}", parent.display()))?;
    }

    let mut writer = if full_dest.exists() {
        // Incremental: open existing
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&full_dest)
            .with_context(|| format!("failed to open: {}", full_dest.display()))?;
        PositionalWriter::from_file(file, full_dest.display().to_string())?
    } else {
        PositionalWriter::new(&full_dest, manifest.size)?
    };

    let mut bytes_sent: u64 = 0;
    let mut remaining = missing_hashes.len();

    while remaining > 0 {
        let chunk_buf = read_frame(transport)?;
        let (chunk_frame, _) = decode_frame(&chunk_buf)?;

        match chunk_frame {
            Frame::ChunkData { offset, length: _length, hash: _hash, data } => {
                writer.write_at(offset, &data)
                    .with_context(|| format!("failed to write at offset {offset} in {}", full_dest.display()))?;
                bytes_sent += data.len() as u64;
                remaining -= 1;
            }
            Frame::Error { code, message } => {
                anyhow::bail!("sender error {code}: {message}");
            }
            other => {
                anyhow::bail!("expected ChunkData, got: {other}");
            }
        }
    }

    writer.finalize()
        .with_context(|| format!("failed to fsync: {}", full_dest.display()))?;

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

/// Read a complete frame from a transport.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .context("failed to read frame length")?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut frame_buf[4..])
        .context("failed to read frame payload")?;
    Ok(frame_buf)
}
