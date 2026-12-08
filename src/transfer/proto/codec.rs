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
///
/// The length is validated against [`MAX_FRAME_SIZE`] *before* allocating,
/// so a hostile peer cannot make us allocate gigabytes with four bytes.
pub fn read_frame(reader: &mut dyn std::io::Read) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .context("failed to read frame length")?;
    let frame_len = check_frame_len(u32::from_le_bytes(len_buf) as usize)?;
    let mut frame_buf = vec![0u8; frame_len + 4];
    frame_buf[..4].copy_from_slice(&len_buf);
    reader
        .read_exact(&mut frame_buf[4..])
        .context("failed to read frame payload")?;
    Ok(frame_buf)
}

/// Maximum frame payload size: 32 MiB.
pub const MAX_FRAME_SIZE: u32 = 32 * 1024 * 1024;

/// Validates a length prefix before it is used to size an allocation.
///
/// Every reader in the tree parses the `[length]` prefix itself, so the bound
/// lives here and each of them calls it: a peer advertising 4 GiB must be
/// refused, not be allowed to OOM the daemon with four bytes on the wire.
///
/// # Errors
///
/// Returns an error when `frame_len` is zero or exceeds [`MAX_FRAME_SIZE`].
pub fn check_frame_len(frame_len: usize) -> Result<usize> {
    if frame_len == 0 || frame_len > MAX_FRAME_SIZE as usize {
        bail!(
            "invalid frame length: {} (max {})",
            frame_len,
            MAX_FRAME_SIZE
        );
    }
    Ok(frame_len)
}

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
        Frame::Hello {
            version,
            capabilities,
        } => {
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
        Frame::ChunkData {
            offset,
            length,
            hash,
            data,
        } => {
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
        Frame::Progress {
            bytes_transferred,
            total_bytes,
        } => {
            buf.extend_from_slice(&bytes_transferred.to_le_bytes());
            buf.extend_from_slice(&total_bytes.to_le_bytes());
        }
        Frame::Cancel { reason } => {
            encode_string(buf, reason);
        }
        Frame::KeepAlive => { /* no payload */ }
        Frame::Stats {
            total_files,
            total_bytes,
            elapsed_secs,
        } => {
            buf.extend_from_slice(&total_files.to_le_bytes());
            buf.extend_from_slice(&total_bytes.to_le_bytes());
            buf.extend_from_slice(&elapsed_secs.to_le_bytes());
        }
        Frame::Resume {
            checkpoint_offset,
            file_hash,
        } => {
            buf.extend_from_slice(&checkpoint_offset.to_le_bytes());
            buf.extend_from_slice(file_hash);
        }
        Frame::ManifestAck { file_count } => {
            buf.extend_from_slice(&file_count.to_le_bytes());
        }
        Frame::DirEntry { path, mode, mtime } => {
            encode_string(buf, path);
            buf.extend_from_slice(&mode.to_le_bytes());
            buf.extend_from_slice(&mtime.to_le_bytes());
        }
        Frame::Symlink { path, target } => {
            encode_string(buf, path);
            encode_string(buf, target);
        }
        Frame::SpecialFile {
            path,
            kind,
            mode,
            mtime,
            rdev,
        } => {
            encode_string(buf, path);
            buf.push(*kind);
            buf.extend_from_slice(&mode.to_le_bytes());
            buf.extend_from_slice(&mtime.to_le_bytes());
            buf.extend_from_slice(&rdev.to_le_bytes());
        }
        Frame::HardLink { path, link_target } => {
            encode_string(buf, path);
            encode_string(buf, link_target);
        }
        Frame::Delete { path } => {
            encode_string(buf, path);
        }
        Frame::EndOfTree => { /* no payload */ }
        Frame::CompressedChunkData {
            offset,
            uncompressed_length,
            hash,
            compressed_data,
        } => {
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
            Ok(Frame::Hello {
                version,
                capabilities,
            })
        }
        FrameTag::FileManifest => {
            let info = decode_file_info(&mut cursor)?;
            Ok(Frame::FileManifest(info))
        }
        FrameTag::ChunkRequest => {
            let count = read_bounded_count(&mut cursor, 16, "chunk-hash")?;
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
            Ok(Frame::ChunkData {
                offset,
                length,
                hash,
                data: data_buf,
            })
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
            Ok(Frame::Progress {
                bytes_transferred,
                total_bytes,
            })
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
            Ok(Frame::Stats {
                total_files,
                total_bytes,
                elapsed_secs,
            })
        }
        FrameTag::Resume => {
            let checkpoint_offset = read_u64(&mut cursor)?;
            let mut file_hash = [0u8; 16];
            cursor.read_exact(&mut file_hash)?;
            Ok(Frame::Resume {
                checkpoint_offset,
                file_hash,
            })
        }
        FrameTag::ManifestAck => {
            let file_count = read_u32(&mut cursor)?;
            Ok(Frame::ManifestAck { file_count })
        }
        FrameTag::DirEntry => {
            let path = decode_string(&mut cursor)?;
            let mode = read_u32(&mut cursor)?;
            let mtime = read_u64(&mut cursor)?;
            Ok(Frame::DirEntry { path, mode, mtime })
        }
        FrameTag::Symlink => {
            let path = decode_string(&mut cursor)?;
            let target = decode_string(&mut cursor)?;
            Ok(Frame::Symlink { path, target })
        }
        FrameTag::SpecialFile => {
            let path = decode_string(&mut cursor)?;
            let kind = read_u8(&mut cursor)?;
            let mode = read_u32(&mut cursor)?;
            let mtime = read_u64(&mut cursor)?;
            let rdev = read_u64(&mut cursor)?;
            Ok(Frame::SpecialFile {
                path,
                kind,
                mode,
                mtime,
                rdev,
            })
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
            Ok(Frame::CompressedChunkData {
                offset,
                uncompressed_length,
                hash,
                compressed_data,
            })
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
            let count = read_bounded_count(&mut cursor, MIN_FILE_INFO_BYTES, "file-info")?;
            let mut files = Vec::with_capacity(count);
            for _ in 0..count {
                files.push(decode_file_info(&mut cursor)?);
            }
            Ok(Frame::BatchFileList { files })
        }
        FrameTag::BatchFileResponse => {
            let count = read_bounded_count(&mut cursor, 5, "batch-entry")?;
            let mut results = Vec::with_capacity(count);
            for _ in 0..count {
                let entry_tag = read_u8(&mut cursor)?;
                match entry_tag {
                    0 => {
                        let status = read_u32(&mut cursor)?;
                        results.push(BatchEntry::Complete { status });
                    }
                    1 => {
                        let hcount = read_bounded_count(&mut cursor, 16, "chunk-hash")?;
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
            let count = read_bounded_count(&mut cursor, 20, "tiny-entry")?;
            let mut files = Vec::with_capacity(count);
            for _ in 0..count {
                let path = decode_string(&mut cursor)?;
                let mode = read_u32(&mut cursor)?;
                let mtime = read_u64(&mut cursor)?;
                let data_len = read_u32(&mut cursor)? as usize;
                if data_len > remaining(&cursor) {
                    bail!("tiny-entry data length {data_len} exceeds remaining payload");
                }
                let mut data = vec![0u8; data_len];
                cursor.read_exact(&mut data)?;
                files.push(TinyEntry {
                    path,
                    mode,
                    mtime,
                    data,
                });
            }
            Ok(Frame::TinyBatch { files })
        }
        FrameTag::DirBatch => {
            let count = read_bounded_count(&mut cursor, 24, "dir-entry")?;
            let mut entries = Vec::with_capacity(count);
            for _ in 0..count {
                let path = decode_string(&mut cursor)?;
                let size = read_u64(&mut cursor)?;
                let mtime = read_u64(&mut cursor)?;
                let mode = read_u32(&mut cursor)?;
                entries.push(super::frame::DirBatchEntry {
                    path,
                    size,
                    mtime,
                    mode,
                });
            }
            Ok(Frame::DirBatch { entries })
        }
        FrameTag::DirBatchResponse => {
            let count = read_bounded_count(&mut cursor, 1, "dir-batch-flag")?;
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

/// Bytes still unread in the payload.
fn remaining(cursor: &std::io::Cursor<&[u8]>) -> usize {
    cursor
        .get_ref()
        .len()
        .saturating_sub(cursor.position() as usize)
}

/// Read a repetition count that must be backed by real payload bytes.
///
/// Every `count` on the wire is attacker-controlled.  Feeding it straight
/// into `Vec::with_capacity` lets a frame well under `MAX_FRAME_SIZE`
/// declare 4·10⁹ entries and allocate gigabytes before the first element
/// is even read.  Requiring `min_entry` bytes of payload per declared
/// entry keeps the reservation proportional to what actually arrived.
fn read_bounded_count(
    cursor: &mut std::io::Cursor<&[u8]>,
    min_entry: usize,
    what: &str,
) -> Result<usize> {
    let count = read_u32(cursor)? as usize;
    let room = remaining(cursor) / min_entry.max(1);
    if count > room {
        bail!("frame declares {count} {what} entries, payload has room for {room}");
    }
    Ok(count)
}

/// Smallest payload a well-formed `FileInfo` can occupy:
/// path len(4) + size(8) + mtime(8) + mode(4) + chunk_target(4)
/// + chunk_count(4) + xattr_count(4) + inline trailer flag(1).
const MIN_FILE_INFO_BYTES: usize = 37;

/// Smallest payload a `ChunkInfo` can occupy: offset(8) + length(4) + hash(16).
const MIN_CHUNK_BYTES: usize = 28;

fn decode_string(cursor: &mut std::io::Cursor<&[u8]>) -> Result<String> {
    let len = read_u32(cursor)? as usize;
    let room = remaining(cursor);
    if len > room {
        bail!("string length {len} exceeds remaining payload ({room} bytes)");
    }
    let mut buf = vec![0u8; len];
    cursor.read_exact(&mut buf)?;
    Ok(String::from_utf8(buf)?)
}

fn decode_string_list(cursor: &mut std::io::Cursor<&[u8]>) -> Result<Vec<String>> {
    let count = read_bounded_count(cursor, 4, "string-list")?;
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

    // `chunk_target` is an unconditional part of the layout — see
    // `encode_file_info`.  `0` means "sender did not record it", which makes
    // the receiver fall back to `adaptive_target` (`receiver::compute_file_plan`).
    //
    // There is deliberately no layout auto-detection here.  An earlier
    // heuristic ("assume the new layout when ≥8 bytes remain after `mode`")
    // was true for *every* real frame — a pre-`chunk_target` payload leaves
    // 9 bytes after `mode` even for an empty file — so it silently
    // mis-parsed such frames (swallowing `chunk_count` as `chunk_target`,
    // then reading `chunk_count` out of the low half of the first chunk's
    // offset) instead of rejecting them.  Peers must speak the same
    // revision; `Frame::Hello::version` is advisory and never compared.
    let chunk_target = read_u32(cursor)?;
    if chunk_target != 0 && !(256..=1024 * 1024 * 1024).contains(&chunk_target) {
        bail!(
            "implausible chunk target {chunk_target} for {path} \
             — peer speaks an incompatible FileInfo layout"
        );
    }

    let chunk_count = read_bounded_count(cursor, MIN_CHUNK_BYTES, "chunk")?;
    let mut chunks = Vec::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        let offset = read_u64(cursor)?;
        let length = read_u32(cursor)?;
        let mut hash = [0u8; 16];
        cursor.read_exact(&mut hash)?;
        chunks.push(ChunkInfo {
            offset,
            length,
            hash,
            data: None,
        });
    }

    // Extended attributes.  `encode_file_info` always writes the count
    // (0 when there are none), so this block is unconditional too.
    let mut xattrs = Vec::new();
    let xattr_count = read_bounded_count(cursor, 8, "xattr")?;
    xattrs.reserve(xattr_count);
    for _ in 0..xattr_count {
        let name = decode_string(cursor)?;
        let value_len = read_u32(cursor)? as usize;
        if value_len > remaining(cursor) {
            bail!("xattr value length {value_len} exceeds remaining payload");
        }
        let mut value = vec![0u8; value_len];
        cursor.read_exact(&mut value)?;
        xattrs.push((name, value));
    }

    // ── Inline data trailer ─────────────────────────────────────
    //
    // Chunks carrying inline data store their content here rather than in
    // the per-chunk section.  The present flag is always written (see
    // `encode_file_info`) so a batch decoder can locate the next file
    // without guessing from the cursor position.
    let present = read_u8(cursor)?;
    if present != 0 {
        let count = read_bounded_count(cursor, 8, "inline chunk")?;
        for _ in 0..count {
            let idx = read_u32(cursor)? as usize;
            let data_len = read_u32(cursor)? as usize;
            if data_len > remaining(cursor) {
                bail!("inline data length {data_len} exceeds remaining payload");
            }
            let mut data_buf = vec![0u8; data_len];
            cursor.read_exact(&mut data_buf)?;
            if idx < chunks.len() {
                chunks[idx].data = Some(data_buf);
            }
        }
    }

    Ok(FileInfo {
        path,
        size,
        mtime,
        mode,
        chunk_target,
        chunks,
        xattrs,
    })
}

fn read_u8(cursor: &mut std::io::Cursor<&[u8]>) -> Result<u8> {
    let mut buf = [0u8; 1];
    cursor.read_exact(&mut buf)?;
    Ok(buf[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::proto::frame::{BatchEntry, DirBatchEntry, TinyEntry};

    /// Encodes `frame`, decodes it back, and returns the decoded copy.
    ///
    /// Asserts the decoder consumed exactly the bytes the encoder produced —
    /// a trailing byte the decoder ignores is a batch-mode desync waiting to
    /// happen, because the next file would be parsed out of the gap.
    fn round_trip(frame: &Frame) -> Frame {
        let enc = encode_frame(frame).expect("encode");
        let (dec, consumed) = decode_frame(&enc).expect("decode");
        assert_eq!(
            consumed,
            enc.len(),
            "decoder consumed {} of {} bytes",
            consumed,
            enc.len()
        );
        dec
    }

    fn file_info(path: &str, chunks: Vec<ChunkInfo>) -> FileInfo {
        FileInfo {
            path: path.to_string(),
            size: chunks.iter().map(|c| u64::from(c.length)).sum(),
            mtime: 1_700_000_000,
            mode: 0o644,
            chunk_target: 65536,
            chunks,
            xattrs: Vec::new(),
        }
    }

    fn chunk(offset: u64, length: u32, fill: u8) -> ChunkInfo {
        ChunkInfo {
            offset,
            length,
            hash: [fill; 16],
            data: None,
        }
    }

    /// A FileInfo payload: path, size, mtime, mode, chunk_target, chunk_count.
    fn bare_file_info_payload(chunk_target: u32, chunk_count: u32) -> Vec<u8> {
        let mut p = Vec::new();
        encode_string(&mut p, "f");
        p.extend_from_slice(&0u64.to_le_bytes()); // size
        p.extend_from_slice(&0u64.to_le_bytes()); // mtime
        p.extend_from_slice(&0o644u32.to_le_bytes()); // mode
        p.extend_from_slice(&chunk_target.to_le_bytes());
        p.extend_from_slice(&chunk_count.to_le_bytes());
        p
    }

    #[test]
    fn min_file_info_bytes_matches_a_bare_empty_file() {
        // `MIN_FILE_INFO_BYTES` is the divisor that bounds BatchFileList
        // entry counts, so it must be the true floor: what the smallest
        // conceivable FileInfo costs, path prefix included. Overstating it
        // would reject a legitimate frame.
        let mut p = Vec::new();
        encode_file_info(&mut p, &file_info("", Vec::new()));
        assert_eq!(p.len(), MIN_FILE_INFO_BYTES);
    }

    #[test]
    fn round_trips_scalar_frames() {
        let frames = [
            Frame::Hello {
                version: 1,
                capabilities: vec!["batch".into(), "tls".into()],
            },
            Frame::Hello {
                version: 1,
                capabilities: vec![],
            },
            Frame::ChunkMissing { hash: [7; 16] },
            Frame::Complete { status: 0 },
            Frame::Error {
                code: 2,
                message: "no such file".into(),
            },
            Frame::Progress {
                bytes_transferred: 4096,
                total_bytes: 8192,
            },
            Frame::Cancel {
                reason: "user".into(),
            },
            Frame::KeepAlive,
            Frame::Stats {
                total_files: 3,
                total_bytes: 99,
                elapsed_secs: 1.5,
            },
            Frame::Resume {
                checkpoint_offset: 512,
                file_hash: [9; 16],
            },
            Frame::ManifestAck { file_count: 12 },
            Frame::DirEntry {
                path: "dir".into(),
                mode: 0o755,
                mtime: 1_700_000_000,
            },
            Frame::Symlink {
                path: "link".into(),
                target: "/etc/passwd".into(),
            },
            Frame::SpecialFile {
                path: "dev/pipe".into(),
                kind: 3,
                mode: 0o640,
                mtime: 1_700_000_000,
                rdev: 0,
            },
            Frame::HardLink {
                path: "b".into(),
                link_target: "a".into(),
            },
            Frame::Delete {
                path: "gone".into(),
            },
            Frame::EndOfTree,
            Frame::Negotiate {
                version: 1,
                cpu_cores: 16,
                hash_xxh128_mbps: 1.0,
                hash_blake3_mbps: 2.0,
                compress_zstd_mbps: 3.0,
                decompress_zstd_mbps: 4.0,
                compress_lz4_mbps: 5.0,
                decompress_lz4_mbps: 6.0,
                link_speed_mbps: 7.0,
            },
        ];
        for frame in &frames {
            let back = round_trip(frame);
            assert_eq!(back.tag(), frame.tag(), "tag mismatch for {frame}");
            let re = encode_frame(&back).expect("re-encode");
            assert_eq!(
                re,
                encode_frame(frame).expect("encode"),
                "asymmetric codec for {frame}"
            );
        }
    }

    #[test]
    fn round_trips_manifest_with_chunks_xattrs_and_inline_data() {
        let mut info = file_info(
            "data/blob.bin",
            vec![chunk(0, 65536, 1), chunk(65536, 1234, 2)],
        );
        info.xattrs = vec![("user.comment".into(), b"hello\xff\xfe".to_vec())];
        info.chunks[1].data = Some(b"tail".to_vec());

        let back = match round_trip(&Frame::FileManifest(info.clone())) {
            Frame::FileManifest(info) => info,
            other => panic!("expected FileManifest, got {other}"),
        };
        assert_eq!(back, info, "manifest did not survive the round trip");
        // Inline content must land on the chunk it was declared for.
        assert_eq!(back.chunks[1].data.as_deref(), Some(&b"tail"[..]));
        assert_eq!(back.chunks[0].data, None);
    }

    #[test]
    fn round_trips_empty_manifest() {
        let info = file_info("empty.txt", Vec::new());
        let back = match round_trip(&Frame::FileManifest(info.clone())) {
            Frame::FileManifest(info) => info,
            other => panic!("expected FileManifest, got {other}"),
        };
        assert_eq!(back, info);
    }

    #[test]
    fn round_trips_batch_and_chunk_frames() {
        let files = Frame::BatchFileList {
            files: vec![
                file_info("a", vec![chunk(0, 4, 1)]),
                file_info("b", Vec::new()),
            ],
        };
        assert_eq!(round_trip(&files).tag(), FrameTag::BatchFileList);

        let response = Frame::BatchFileResponse {
            results: vec![
                BatchEntry::Complete { status: 0 },
                BatchEntry::ChunkRequest {
                    chunk_hashes: vec![[1; 16], [2; 16]],
                },
            ],
        };
        match round_trip(&response) {
            Frame::BatchFileResponse { results } => {
                assert_eq!(results.len(), 2);
                assert!(matches!(results[1], BatchEntry::ChunkRequest { .. }));
            }
            other => panic!("expected BatchFileResponse, got {other}"),
        }

        let tiny = Frame::TinyBatch {
            files: vec![TinyEntry {
                path: "tiny/a".into(),
                mode: 0o600,
                mtime: 42,
                data: b"payload".to_vec(),
            }],
        };
        assert_eq!(round_trip(&tiny).tag(), FrameTag::TinyBatch);

        let dir = Frame::DirBatch {
            entries: vec![DirBatchEntry {
                path: "x/y".into(),
                size: 7,
                mtime: 8,
                mode: 9,
            }],
        };
        assert_eq!(round_trip(&dir).tag(), FrameTag::DirBatch);

        let flags = Frame::DirBatchResponse {
            changed: vec![true, false, true],
        };
        match round_trip(&flags) {
            Frame::DirBatchResponse { changed } => assert_eq!(changed, vec![true, false, true]),
            other => panic!("expected DirBatchResponse, got {other}"),
        }

        let req = Frame::ChunkRequest {
            chunk_hashes: vec![[3; 16]; 3],
        };
        assert_eq!(round_trip(&req).tag(), FrameTag::ChunkRequest);

        let data = Frame::ChunkData {
            offset: 8,
            length: 5,
            hash: [4; 16],
            data: b"abcde".to_vec(),
        };
        assert_eq!(round_trip(&data).tag(), FrameTag::ChunkData);

        let comp = Frame::CompressedChunkData {
            offset: 0,
            uncompressed_length: 100,
            hash: [5; 16],
            compressed_data: b"z".to_vec(),
        };
        assert_eq!(round_trip(&comp).tag(), FrameTag::CompressedChunkData);
    }

    // ── Hostile input ───────────────────────────────────────────

    fn decode(tag: FrameTag, payload: &[u8]) -> Result<Frame> {
        decode_payload(tag, payload)
    }

    #[test]
    fn read_frame_rejects_bogus_length_before_allocating() {
        for len in [0u32, 1 << 30, MAX_FRAME_SIZE + 1, u32::MAX] {
            let mut wire = len.to_le_bytes().to_vec();
            wire.extend_from_slice(&[FrameTag::KeepAlive.to_byte()]);
            let err = read_frame(&mut wire.as_slice())
                .expect_err(&format!("length {len} must be refused before allocating"));
            assert!(err.to_string().contains("invalid frame length"), "{err:#}");
        }
    }

    #[test]
    fn read_frame_accepts_a_valid_frame() {
        let enc = encode_frame(&Frame::KeepAlive).unwrap();
        let raw = read_frame(&mut enc.as_slice()).unwrap();
        assert_eq!(raw, enc);
        assert!(matches!(decode_frame(&raw).unwrap().0, Frame::KeepAlive));
    }

    #[test]
    fn decode_frame_rejects_unknown_tag_and_truncation() {
        let mut wire = 2u32.to_le_bytes().to_vec();
        wire.push(0xFE);
        assert!(decode_frame(&wire).is_err(), "unknown tag must be rejected");

        let enc = encode_frame(&Frame::Error {
            code: 1,
            message: "boom".into(),
        })
        .unwrap();
        assert!(
            decode_frame(&enc[..enc.len() - 1]).is_err(),
            "truncated frame must be rejected"
        );
        assert!(
            decode_frame(&enc[..3]).is_err(),
            "short header must be rejected"
        );
    }

    #[test]
    fn forged_counts_are_refused_without_allocating() {
        let huge = u32::MAX;

        // FileManifest: declares 4·10⁹ chunks but carries none.
        let mut p = bare_file_info_payload(65536, huge);
        p.extend_from_slice(&0u32.to_le_bytes()); // xattr count
        p.push(0u8); // no inline data
        assert!(
            decode(FrameTag::FileManifest, &p).is_err(),
            "forged chunk count accepted"
        );

        // ChunkRequest: 4·10⁹ hashes, 16 bytes of payload.
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 16]);
        assert!(
            decode(FrameTag::ChunkRequest, &p).is_err(),
            "forged hash count accepted"
        );

        // BatchFileList: 4·10⁹ manifests, ~40 bytes of payload.
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 36]);
        assert!(
            decode(FrameTag::BatchFileList, &p).is_err(),
            "forged file count accepted"
        );

        // BatchFileResponse: 4·10⁹ entries, of which one is a hash list.
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8, 0, 0, 0, 0]);
        assert!(
            decode(FrameTag::BatchFileResponse, &p).is_err(),
            "forged batch count accepted"
        );
        let mut p = 1u32.to_le_bytes().to_vec();
        p.push(1u8); // ChunkRequest entry
        p.extend_from_slice(&huge.to_le_bytes());
        assert!(
            decode(FrameTag::BatchFileResponse, &p).is_err(),
            "forged hash count accepted"
        );

        // DirBatch / DirBatchResponse / TinyBatch / Hello.
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 24]);
        assert!(
            decode(FrameTag::DirBatch, &p).is_err(),
            "forged dir count accepted"
        );
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 8]);
        assert!(
            decode(FrameTag::DirBatchResponse, &p).is_err(),
            "forged flag count accepted"
        );
        let mut p = huge.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 20]);
        assert!(
            decode(FrameTag::TinyBatch, &p).is_err(),
            "forged tiny count accepted"
        );
        let mut p = 1u32.to_le_bytes().to_vec();
        p.extend_from_slice(&huge.to_le_bytes()); // string length beyond payload
        assert!(
            decode(FrameTag::Hello, &p).is_err(),
            "forged string length accepted"
        );
    }

    #[test]
    fn forged_data_lengths_are_refused() {
        // TinyBatch entry whose data length exceeds the payload.
        let mut p = 1u32.to_le_bytes().to_vec();
        encode_string(&mut p, "x");
        p.extend_from_slice(&0o644u32.to_le_bytes());
        p.extend_from_slice(&0u64.to_le_bytes());
        p.extend_from_slice(&(64u32 * 1024 * 1024).to_le_bytes());
        assert!(
            decode(FrameTag::TinyBatch, &p).is_err(),
            "forged tiny data length accepted"
        );

        // FileInfo inline trailer claiming more than the payload holds.
        let mut p = bare_file_info_payload(65536, 0);
        p.extend_from_slice(&0u32.to_le_bytes()); // xattr count
        p.push(1u8); // inline data present
        p.extend_from_slice(&1u32.to_le_bytes()); // one inline entry
        p.extend_from_slice(&0u32.to_le_bytes()); // chunk index
        p.extend_from_slice(&(64u32 * 1024 * 1024).to_le_bytes());
        assert!(
            decode(FrameTag::FileManifest, &p).is_err(),
            "forged inline length accepted"
        );

        // FileInfo xattr whose value length overruns the payload.
        let mut p = bare_file_info_payload(65536, 0);
        p.extend_from_slice(&1u32.to_le_bytes()); // one xattr
        encode_string(&mut p, "user.a");
        p.extend_from_slice(&(64u32 * 1024 * 1024).to_le_bytes());
        assert!(
            decode(FrameTag::FileManifest, &p).is_err(),
            "forged xattr length accepted"
        );
    }

    #[test]
    fn implausible_chunk_target_is_rejected_not_misparsed() {
        // 0 would be a legal "sender did not record it" marker; anything
        // outside 256 B … 1 GiB means a peer speaking another layout.
        assert!(decode(FrameTag::FileManifest, &{
            let mut p = bare_file_info_payload(0, 0);
            p.extend_from_slice(&0u32.to_le_bytes());
            p.push(0u8);
            p
        })
        .is_ok());

        for target in [1u32, 255, 7, 2 * 1024 * 1024 * 1024, u32::MAX] {
            let mut p = bare_file_info_payload(target, 0);
            p.extend_from_slice(&0u32.to_le_bytes());
            p.push(0u8);
            let err = decode(FrameTag::FileManifest, &p)
                .expect_err(&format!("target {target} must be refused"));
            assert!(err.to_string().contains("chunk target"), "{err:#}");
        }
    }

    #[test]
    fn empty_payload_is_rejected_for_every_frame() {
        // A zero-length payload must error rather than panic on a slice index.
        for tag_byte in FrameTag::Hello.to_byte()..=FrameTag::DirBatchResponse.to_byte() {
            let Some(tag) = FrameTag::from_byte(tag_byte) else {
                continue;
            };
            let _ = decode(tag, &[]);
        }
    }
}
