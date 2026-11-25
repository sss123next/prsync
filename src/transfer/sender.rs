//! Sending engine — orchestrates file scan, manifest exchange,
//! and chunk transfer over one or more parallel transport streams.

use std::path::Path;

use anyhow::{Context, Result};

use crate::io::mmap_io::MappedFile;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::{ChunkInfo, Frame};
use crate::transfer::proto::manifest::build_file_manifest;
use crate::transfer::transport::Transport;

use super::pipeline::SyncStats;

/// Send a single file to the receiver over the given transport.
///
/// Protocol flow:
/// 1. Build file manifest (chunk + hash the source file)
/// 2. Send `FileManifest` frame
/// 3. Receive `ChunkRequest` with list of missing chunk hashes
/// 4. Send `ChunkData` frames for each missing chunk
/// 5. Receive `Complete` frame
pub fn send_file(
    transport: &mut dyn Transport,
    source: &Path,
    target_size: u64,
) -> Result<SyncStats> {
    // Build manifest
    let manifest = build_file_manifest(source, target_size)?;
    let total_chunks = manifest.chunks.len() as u64;

    // Send FileManifest
    let frame = Frame::FileManifest(manifest.clone());
    let encoded = encode_frame(&frame)?;
    // Write length, then frame
    transport.write_all(&encoded)?;
    transport.flush()?;

    // Receive ChunkRequest
    let resp_buf = read_frame(transport)?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;

    let requested_hashes = match resp_frame {
        Frame::ChunkRequest { chunk_hashes } => chunk_hashes,
        Frame::Complete { status: _ } => {
            // All chunks matched — no transfer needed
            return Ok(SyncStats {
                total_chunks: total_chunks as usize,
                missing_chunks: 0,
                bytes_sent: 0,
                total_bytes: manifest.size,
            });
        }
        other => {
            anyhow::bail!("unexpected response frame: {other}");
        }
    };

    // Build hash → ChunkInfo map for fast lookup
    let hash_to_chunk: std::collections::HashMap<[u8; 16], &ChunkInfo> = manifest
        .chunks
        .iter()
        .map(|c| (c.hash, c))
        .collect();

    // Memory-map source for zero-copy reads
    let src_file = MappedFile::open(source)
        .with_context(|| format!("failed to mmap source: {}", source.display()))?;
    let src_data = src_file.as_slice();

    // Send requested chunks
    let mut bytes_sent: u64 = 0;
    for hash in &requested_hashes {
        let info = hash_to_chunk
            .get(hash)
            .with_context(|| format!("requested unknown chunk hash"))?;

        let start = info.offset as usize;
        let end = start + info.length as usize;
        let data = &src_data[start..end];

        let data_frame = Frame::ChunkData {
            offset: info.offset,
            length: info.length,
            hash: info.hash,
            data: data.to_vec(),
        };

        let encoded = encode_frame(&data_frame)?;
        transport.write_all(&encoded)?;
        bytes_sent += info.length as u64;

        // Flush periodically to avoid buffering delays
        if bytes_sent % (1024 * 1024) == 0 {
            transport.flush()?;
        }
    }

    transport.flush()?;

    // Receive Complete
    let final_buf = read_frame(transport)?;
    let (final_frame, _) = decode_frame(&final_buf)?;
    match final_frame {
        Frame::Complete { status } => {
            if status != 0 {
                anyhow::bail!("receiver reported error status: {status}");
            }
        }
        other => {
            anyhow::bail!("expected Complete, got: {other}");
        }
    }

    Ok(SyncStats {
        total_chunks: total_chunks as usize,
        missing_chunks: requested_hashes.len(),
        bytes_sent,
        total_bytes: manifest.size,
    })
}

/// Read a complete frame from a transport.
/// Reads the 4-byte length prefix, then the payload.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    transport
        .read_exact(&mut len_buf)
        .context("failed to read frame length")?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4]; // include length prefix
    frame_buf[..4].copy_from_slice(&len_buf);
    transport
        .read_exact(&mut frame_buf[4..])
        .context("failed to read frame payload")?;
    Ok(frame_buf)
}
