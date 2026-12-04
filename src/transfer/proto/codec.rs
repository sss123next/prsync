//! Length-prefixed binary codec for the prsync wire protocol.
//!
//! Wire format: `[length:u32 LE][tag:u8][payload]`
//!
//! The length field covers tag + payload (min 1 byte, max 2^31-1).
//! All multi-byte integers are little-endian.

use std::io::Read;

use anyhow::{bail, Context, Result};

use super::frame::{BatchEntry, ChunkInfo, FileInfo, Frame, FrameTag, TinyEntry};

/// Read a complete length-prefixed frame from any reader.
///
/// Returns the full frame buffer (4-byte length prefix + tag + payload),
/// suitable for passing to [`decode_frame`].
pub fn read_frame(reader: &mut dyn std::io::Read) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .context("failed to read frame length")?;
    let frame_len = u32::from_le_bytes(len_buf) as usize;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    reader
        .read_exact(&mut frame_buf[4..])
        .context("failed to read frame payload")?;
    Ok(frame_buf)
}

/// Maximum frame payload size: 32 MiB.
pub const MAX_FRAME_SIZE: u32 = 32 * 1024 * 1024;

/// Encode a frame into a byte vector ready for transport.
pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>> {
    let mut payload = Vec::new();
    encode_payload(&mut payload, frame)?;

    let tag = frame.tag().to_byte();

    // Build wire frame: [length:u32][tag:u8][payload]
    let frame_len = 1 + payload.len() as u32; // tag + payload
    let mut buf = Vec::with_capacity(4 + frame_len as usize);
    buf.extend_from_slice(&frame_len.to_le_bytes());
    buf.push(tag);
    buf.extend_from_slice(&payload);

    Ok(buf)
}

/// Decode a frame from a byte slice containing exactly one frame.
///
/// Returns the decoded frame and the number of bytes consumed.
pub fn decode_frame(data: &[u8]) -> Result<(Frame, usize)> {
    if data.len() < 5 {
        bail!("frame too short: {} bytes (need at least 5)", data.len());
    }

    let frame_len = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if frame_len > MAX_FRAME_SIZE as usize {
        bail!("frame too large: {} > max {}", frame_len, MAX_FRAME_SIZE);
    }
    if data.len() < 4 + frame_len {
        bail!(
            "incomplete frame: need {} bytes, have {}",
            4 + frame_len,
            data.len()
        );
    }

    let tag_byte = data[4];
    let tag = FrameTag::from_byte(tag_byte)
        .with_context(|| format!("invalid frame tag: 0x{tag_byte:02x}"))?;

    let payload = &data[5..4 + frame_len];
    let frame = decode_payload(tag, payload)?;

    Ok((frame, 4 + frame_len))
}

// ── Payload encoding ─────────────────────────────────────────────

fn encode_payload(buf: &mut Vec<u8>, frame: &Frame) -> Result<()> {
    match frame {
        Frame::Hello { version, capabilities } => {
            buf.extend_from_slice(&version.to_le_bytes());
            encode_string_list(buf, capabilities);
        }
        Frame::FileManifest(info) => encode_file_info(buf, info),
        Frame::ChunkRequest { chunk_hashes } => {
            let count = chunk_hashes.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for hash in chunk_hashes {
                buf.extend_from_slice(hash);
            }
        }
        Frame::ChunkData { offset, length, hash, data } => {
            buf.extend_from_slice(&offset.to_le_bytes());
            buf.extend_from_slice(&length.to_le_bytes());
            buf.extend_from_slice(hash);
            buf.extend_from_slice(data);
        }
        Frame::ChunkMissing { hash } => {
            buf.extend_from_slice(hash);
        }
        Frame::Complete { status } => {
            buf.extend_from_slice(&status.to_le_bytes());
        }
        Frame::Error { code, message } => {
            buf.extend_from_slice(&code.to_le_bytes());
            encode_string(buf, message);
        }
        Frame::Progress { bytes_transferred, total_bytes } => {
            buf.extend_from_slice(&bytes_transferred.to_le_bytes());
            buf.extend_from_slice(&total_bytes.to_le_bytes());
        }
        Frame::Cancel { reason } => {
            encode_string(buf, reason);
        }
        Frame::KeepAlive => { /* no payload */ }
        Frame::Stats { total_files, total_bytes, elapsed_secs } => {
            buf.extend_from_slice(&total_files.to_le_bytes());
            buf.extend_from_slice(&total_bytes.to_le_bytes());
            buf.extend_from_slice(&elapsed_secs.to_le_bytes());
        }
        Frame::Resume { checkpoint_offset, file_hash } => {
            buf.extend_from_slice(&checkpoint_offset.to_le_bytes());
            buf.extend_from_slice(file_hash);
        }
        Frame::ManifestAck { file_count } => {
            buf.extend_from_slice(&file_count.to_le_bytes());
        }
        Frame::DirEntry { path, mode } => {
            encode_string(buf, path);
            buf.extend_from_slice(&mode.to_le_bytes());
        }
        Frame::Symlink { path, target } => {
            encode_string(buf, path);
            encode_string(buf, target);
        }
        Frame::HardLink { path, link_target } => {
            encode_string(buf, path);
            encode_string(buf, link_target);
        }
        Frame::Delete { path } => {
            encode_string(buf, path);
        }
        Frame::EndOfTree => { /* no payload */ }
        Frame::CompressedChunkData { offset, uncompressed_length, hash, compressed_data } => {
            buf.extend_from_slice(&offset.to_le_bytes());
            buf.extend_from_slice(&uncompressed_length.to_le_bytes());
            buf.extend_from_slice(hash);
            buf.extend_from_slice(compressed_data);
        }
        Frame::Negotiate {
            version,
            cpu_cores,
            hash_xxh128_mbps,
            hash_blake3_mbps,
            compress_zstd_mbps,
            decompress_zstd_mbps,
            compress_lz4_mbps,
            decompress_lz4_mbps,
            link_speed_mbps,
        } => {
            buf.extend_from_slice(&version.to_le_bytes());
            buf.extend_from_slice(&cpu_cores.to_le_bytes());
            buf.extend_from_slice(&hash_xxh128_mbps.to_le_bytes());
            buf.extend_from_slice(&hash_blake3_mbps.to_le_bytes());
            buf.extend_from_slice(&compress_zstd_mbps.to_le_bytes());
            buf.extend_from_slice(&decompress_zstd_mbps.to_le_bytes());
            buf.extend_from_slice(&compress_lz4_mbps.to_le_bytes());
            buf.extend_from_slice(&decompress_lz4_mbps.to_le_bytes());
            buf.extend_from_slice(&link_speed_mbps.to_le_bytes());
        }
        Frame::BatchFileList { files } => {
            let count = files.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for file in files {
                encode_file_info(buf, file);
            }
        }
        Frame::BatchFileResponse { results } => {
            let count = results.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for result in results {
                match result {
                    BatchEntry::Complete { status } => {
                        buf.push(0u8);
                        buf.extend_from_slice(&status.to_le_bytes());
                    }
                    BatchEntry::ChunkRequest { chunk_hashes } => {
                        buf.push(1u8);
                        let hcount = chunk_hashes.len() as u32;
                        buf.extend_from_slice(&hcount.to_le_bytes());
                        for hash in chunk_hashes {
                            buf.extend_from_slice(hash);
                        }
                    }
                }
            }
        }
        Frame::TinyBatch { files } => {
            let count = files.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for entry in files {
                encode_string(buf, &entry.path);
                buf.extend_from_slice(&entry.mode.to_le_bytes());
                buf.extend_from_slice(&entry.mtime.to_le_bytes());
                let data_len = entry.data.len() as u32;
                buf.extend_from_slice(&data_len.to_le_bytes());
                buf.extend_from_slice(&entry.data);
            }
        }
        Frame::DirBatch { entries } => {
            let count = entries.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for entry in entries {
                encode_string(buf, &entry.path);
                buf.extend_from_slice(&entry.size.to_le_bytes());
                buf.extend_from_slice(&entry.mtime.to_le_bytes());
                buf.extend_from_slice(&entry.mode.to_le_bytes());
            }
        }
        Frame::DirBatchResponse { changed } => {
            let count = changed.len() as u32;
            buf.extend_from_slice(&count.to_le_bytes());
            for &is_changed in changed {
                buf.push(if is_changed { 1u8 } else { 0u8 });
            }
        }
    }
    Ok(())
}

// ── Payload decoding ─────────────────────────────────────────────

fn decode_payload(tag: FrameTag, data: &[u8]) -> Result<Frame> {
    let mut cursor = std::io::Cursor::new(data);
    match tag {
        FrameTag::Hello => {
            let version = read_u32(&mut cursor)?;
            let capabilities = decode_string_list(&mut cursor)?;
            Ok(Frame::Hello { version, capabilities })
        }
        FrameTag::FileManifest => {
            let info = decode_file_info(&mut cursor)?;
            Ok(Frame::FileManifest(info))
        }
        FrameTag::ChunkRequest => {
            let count = read_u32(&mut cursor)? as usize;
            let mut chunk_hashes = Vec::with_capacity(count);
            for _ in 0..count {
                let mut hash = [0u8; 16];
                cursor.read_exact(&mut hash)?;
                chunk_hashes.push(hash);
            }
            Ok(Frame::ChunkRequest { chunk_hashes })
        }
        FrameTag::ChunkData => {
            let offset = read_u64(&mut cursor)?;
            let length = read_u32(&mut cursor)?;
            let mut hash = [0u8; 16];
            cursor.read_exact(&mut hash)?;
            let remaining = data.len() as u64 - cursor.position();
            let mut data_buf = vec![0u8; remaining as usize];
            cursor.read_exact(&mut data_buf)?;
            Ok(Frame::ChunkData { offset, length, hash, data: data_buf })
        }
        FrameTag::ChunkMissing => {
            let mut hash = [0u8; 16];
            cursor.read_exact(&mut hash)?;
            Ok(Frame::ChunkMissing { hash })
        }
        FrameTag::Complete => {
            let status = read_u32(&mut cursor)?;
            Ok(Frame::Complete { status })
        }
        FrameTag::Error => {
            let code = read_u32(&mut cursor)?;
            let message = decode_string(&mut cursor)?;
            Ok(Frame::Error { code, message })
        }
        FrameTag::Progress => {
            let bytes_transferred = read_u64(&mut cursor)?;
            let total_bytes = read_u64(&mut cursor)?;
            Ok(Frame::Progress { bytes_transferred, total_bytes })
        }
        FrameTag::Cancel => {
            let reason = decode_string(&mut cursor)?;
            Ok(Frame::Cancel { reason })
        }
        FrameTag::KeepAlive => Ok(Frame::KeepAlive),
        FrameTag::Stats => {
            let total_files = read_u32(&mut cursor)?;
            let total_bytes = read_u64(&mut cursor)?;
            let elapsed_secs = read_f64(&mut cursor)?;
            Ok(Frame::Stats { total_files, total_bytes, elapsed_secs })
        }
        FrameTag::Resume => {
            let checkpoint_offset = read_u64(&mut cursor)?;
            let mut file_hash = [0u8; 16];
            cursor.read_exact(&mut file_hash)?;
            Ok(Frame::Resume { checkpoint_offset, file_hash })
        }
        FrameTag::ManifestAck => {
            let file_count = read_u32(&mut cursor)?;
            Ok(Frame::ManifestAck { file_count })
        }
        FrameTag::DirEntry => {
            let path = decode_string(&mut cursor)?;
            let mode = read_u32(&mut cursor)?;
            Ok(Frame::DirEntry { path, mode })
        }
        FrameTag::Symlink => {
            let path = decode_string(&mut cursor)?;
            let target = decode_string(&mut cursor)?;
            Ok(Frame::Symlink { path, target })
        }
        FrameTag::HardLink => {
            let path = decode_string(&mut cursor)?;
            let link_target = decode_string(&mut cursor)?;
            Ok(Frame::HardLink { path, link_target })
        }
        FrameTag::Delete => {
            let path = decode_string(&mut cursor)?;
            Ok(Frame::Delete { path })
        }
        FrameTag::EndOfTree => Ok(Frame::EndOfTree),
        FrameTag::CompressedChunkData => {
            let offset = read_u64(&mut cursor)?;
            let uncompressed_length = read_u32(&mut cursor)?;
            let mut hash = [0u8; 16];
            cursor.read_exact(&mut hash)?;
            let remaining = data.len() as u64 - cursor.position();
            let mut compressed_data = vec![0u8; remaining as usize];
            cursor.read_exact(&mut compressed_data)?;
            Ok(Frame::CompressedChunkData { offset, uncompressed_length, hash, compressed_data })
        }
        FrameTag::Negotiate => {
            let version = read_u32(&mut cursor)?;
            let cpu_cores = read_u32(&mut cursor)?;
            let hash_xxh128_mbps = read_f64(&mut cursor)?;
            let hash_blake3_mbps = read_f64(&mut cursor)?;
            let compress_zstd_mbps = read_f64(&mut cursor)?;
            let decompress_zstd_mbps = read_f64(&mut cursor)?;
            let compress_lz4_mbps = read_f64(&mut cursor)?;
            let decompress_lz4_mbps = read_f64(&mut cursor)?;
            let link_speed_mbps = read_f64(&mut cursor)?;
            Ok(Frame::Negotiate {
                version,
                cpu_cores,
                hash_xxh128_mbps,
                hash_blake3_mbps,
                compress_zstd_mbps,
                decompress_zstd_mbps,
                compress_lz4_mbps,
                decompress_lz4_mbps,
                link_speed_mbps,
            })
        }
        FrameTag::BatchFileList => {
            let count = read_u32(&mut cursor)? as usize;
            let mut files = Vec::with_capacity(count);
            for _ in 0..count {
                files.push(decode_file_info(&mut cursor)?);
            }
            Ok(Frame::BatchFileList { files })
        }
        FrameTag::BatchFileResponse => {
            let count = read_u32(&mut cursor)? as usize;
            let mut results = Vec::with_capacity(count);
            for _ in 0..count {
                let entry_tag = read_u8(&mut cursor)?;
                match entry_tag {
                    0 => {
                        let status = read_u32(&mut cursor)?;
                        results.push(BatchEntry::Complete { status });
                    }
                    1 => {
                        let hcount = read_u32(&mut cursor)? as usize;
                        let mut chunk_hashes = Vec::with_capacity(hcount);
                        for _ in 0..hcount {
                            let mut hash = [0u8; 16];
                            cursor.read_exact(&mut hash)?;
                            chunk_hashes.push(hash);
                        }
                        results.push(BatchEntry::ChunkRequest { chunk_hashes });
                    }
                    _ => bail!("invalid BatchEntry tag: {entry_tag}"),
                }
            }
            Ok(Frame::BatchFileResponse { results })
        }
        FrameTag::TinyBatch => {
            let count = read_u32(&mut cursor)? as usize;
            let mut files = Vec::with_capacity(count);
            for _ in 0..count {
                let path = decode_string(&mut cursor)?;
                let mode = read_u32(&mut cursor)?;
                let mtime = read_u64(&mut cursor)?;
                let data_len = read_u32(&mut cursor)? as usize;
                let mut data = vec![0u8; data_len];
                cursor.read_exact(&mut data)?;
                files.push(TinyEntry { path, mode, mtime, data });
            }
            Ok(Frame::TinyBatch { files })
        }
        FrameTag::DirBatch => {
            let count = read_u32(&mut cursor)? as usize;
            let mut entries = Vec::with_capacity(count);
            for _ in 0..count {
                let path = decode_string(&mut cursor)?;
                let size = read_u64(&mut cursor)?;
                let mtime = read_u64(&mut cursor)?;
                let mode = read_u32(&mut cursor)?;
                entries.push(super::frame::DirBatchEntry { path, size, mtime, mode });
            }
            Ok(Frame::DirBatch { entries })
        }
        FrameTag::DirBatchResponse => {
            let count = read_u32(&mut cursor)? as usize;
            let mut changed = Vec::with_capacity(count);
            for _ in 0..count {
                let byte = read_u8(&mut cursor)?;
                changed.push(byte != 0);
            }
            Ok(Frame::DirBatchResponse { changed })
        }
    }
}

// ── Encoding helpers ─────────────────────────────────────────────

fn encode_string(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len() as u32;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn encode_string_list(buf: &mut Vec<u8>, list: &[String]) {
    let count = list.len() as u32;
    buf.extend_from_slice(&count.to_le_bytes());
    for s in list {
        encode_string(buf, s);
    }
}

fn encode_file_info(buf: &mut Vec<u8>, info: &FileInfo) {
    encode_string(buf, &info.path);
    buf.extend_from_slice(&info.size.to_le_bytes());
    buf.extend_from_slice(&info.mtime.to_le_bytes());
    buf.extend_from_slice(&info.mode.to_le_bytes());
    buf.extend_from_slice(&info.chunk_target.to_le_bytes());

    let chunk_count = info.chunks.len() as u32;
    buf.extend_from_slice(&chunk_count.to_le_bytes());
    for chunk in &info.chunks {
        buf.extend_from_slice(&chunk.offset.to_le_bytes());
        buf.extend_from_slice(&chunk.length.to_le_bytes());
        buf.extend_from_slice(&chunk.hash);
        // NOTE: inline data is NOT encoded per-chunk for backward compatibility.
        // Instead, it's appended as a trailer after the xattrs section below.
    }

    // Extended attributes: count, then (name_len, name_bytes, value_len, value_bytes)*
    let xattr_count = info.xattrs.len() as u32;
    buf.extend_from_slice(&xattr_count.to_le_bytes());
    for (name, value) in &info.xattrs {
        encode_string(buf, name);
        let value_len = value.len() as u32;
        buf.extend_from_slice(&value_len.to_le_bytes());
        buf.extend_from_slice(value);
    }

    // ── Inline data trailer (after xattrs) ──────────────────────
    //
    // Chunks with inline data store their content here rather than
    // in the per-chunk section.  The present flag is ALWAYS written
    // (0 = no inline data, 1 = inline data follows) so the decoder
    // can unambiguously find the next file in batch mode without
    // guessing from cursor position.
    let inline_chunks: Vec<_> = info.chunks.iter().filter(|c| c.data.is_some()).collect();
    if inline_chunks.is_empty() {
        buf.push(0u8); // trailer present flag = no data
    } else {
        buf.push(1u8); // trailer present flag = data follows
        let count = inline_chunks.len() as u32;
        buf.extend_from_slice(&count.to_le_bytes());
        for (idx, chunk) in info.chunks.iter().enumerate() {
            if let Some(ref data) = chunk.data {
                buf.extend_from_slice(&(idx as u32).to_le_bytes());
                buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
                buf.extend_from_slice(data);
            }
        }
    }
}

// ── Decoding helpers ─────────────────────────────────────────────

fn read_u32(cursor: &mut std::io::Cursor<&[u8]>) -> Result<u32> {
    let mut buf = [0u8; 4];
    cursor.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(cursor: &mut std::io::Cursor<&[u8]>) -> Result<u64> {
    let mut buf = [0u8; 8];
    cursor.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

fn read_f64(cursor: &mut std::io::Cursor<&[u8]>) -> Result<f64> {
    let mut buf = [0u8; 8];
    cursor.read_exact(&mut buf)?;
    Ok(f64::from_le_bytes(buf))
}

fn decode_string(cursor: &mut std::io::Cursor<&[u8]>) -> Result<String> {
    let len = read_u32(cursor)? as usize;
    let mut buf = vec![0u8; len];
    cursor.read_exact(&mut buf)?;
    Ok(String::from_utf8(buf)?)
}

fn decode_string_list(cursor: &mut std::io::Cursor<&[u8]>) -> Result<Vec<String>> {
    let count = read_u32(cursor)? as usize;
    let mut list = Vec::with_capacity(count);
    for _ in 0..count {
        list.push(decode_string(cursor)?);
    }
    Ok(list)
}

fn decode_file_info(cursor: &mut std::io::Cursor<&[u8]>) -> Result<FileInfo> {
    let path = decode_string(cursor)?;
    let size = read_u64(cursor)?;
    let mtime = read_u64(cursor)?;
    let mode = read_u32(cursor)?;

    // chunk_target: new senders always write it; old senders don't.
    // Check if we have at least 4 more bytes available after mode
    // before the remaining payload would be exhausted by chunk_count
    // + chunk data + xattrs + inline trailer.  As a heuristic, if
    // there are at least 8 bytes left after mode, assume new format
    // (4 bytes chunk_target + 4 bytes chunk_count minimum).
    // Old format jumps straight to chunk_count.
    let remaining = cursor.get_ref().len() as u64 - cursor.position();
    let chunk_target = if remaining >= 8 {
        read_u32(cursor)?
    } else {
        0u32
    };

    let chunk_count = read_u32(cursor)? as usize;
    let mut chunks = Vec::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        let offset = read_u64(cursor)?;
        let length = read_u32(cursor)?;
        let mut hash = [0u8; 16];
        cursor.read_exact(&mut hash)?;
        chunks.push(ChunkInfo { offset, length, hash, data: None });
    }

    // Extended attributes: present only when there is remaining payload data.
    // This keeps backward compatibility with senders that don't support xattrs.
    let mut xattrs = Vec::new();
    if cursor.position() < cursor.get_ref().len() as u64 {
        let xattr_count = read_u32(cursor)? as usize;
        xattrs.reserve(xattr_count);
        for _ in 0..xattr_count {
            let name = decode_string(cursor)?;
            let value_len = read_u32(cursor)? as usize;
            let mut value = vec![0u8; value_len];
            cursor.read_exact(&mut value)?;
            xattrs.push((name, value));
        }
    }

    // ── Inline data trailer (backward compatible) ───────────────
    //
    // After the xattrs block, a new-style sender may append inline
    // chunk data.  Old decoders stop after xattrs because position
    // ≥ len at this point (xattrs consumed all remaining data).
    // New decoders check for one more byte.
    if cursor.position() < cursor.get_ref().len() as u64 {
        let present = read_u8(cursor)?;
        if present != 0 {
            let count = read_u32(cursor)? as usize;
            for _ in 0..count {
                let idx = read_u32(cursor)? as usize;
                let data_len = read_u32(cursor)? as usize;
                let mut data_buf = vec![0u8; data_len];
                cursor.read_exact(&mut data_buf)?;
                if idx < chunks.len() {
                    chunks[idx].data = Some(data_buf);
                }
            }
        }
    }

    Ok(FileInfo { path, size, mtime, mode, chunk_target, chunks, xattrs })
}

fn read_u8(cursor: &mut std::io::Cursor<&[u8]>) -> Result<u8> {
    let mut buf = [0u8; 1];
    cursor.read_exact(&mut buf)?;
    Ok(buf[0])
}
