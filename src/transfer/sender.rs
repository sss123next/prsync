//! Sending engine — orchestrates file scan, manifest exchange,
//! and chunk transfer over one or more parallel transport streams.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::compress::{self, CompressionAlgo, CompressionLevel, Compressor};
use crate::io::mmap_io::MappedFile;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::{ChunkInfo, Frame};
use crate::transfer::proto::manifest::build_file_manifest;
use crate::transfer::transport::{Transport, TransportConfig};

use super::pipeline::SyncStats;

/// Send a single file to the receiver over the given transport.
///
/// When `compress` is `true`, chunk data is compressed with zstd
/// (or the algorithm selected via `compress_level` — level determines
/// zstd level) before sending, using `CompressedChunkData` frames.
/// The receiver must decompress using matching settings.
///
/// If `prebuilt_manifest` is `Some`, the manifest is used directly
/// instead of rebuilding (avoids re-hashing the file).
///
/// Protocol flow:
/// 1. Build file manifest (chunk + hash the source file) — skipped
///    when `prebuilt_manifest` is provided.
/// 2. Send `FileManifest` frame
/// 3. Receive `ChunkRequest` with list of missing chunk hashes
/// 4. Send `ChunkData` (or `CompressedChunkData`) frames
/// 5. Receive `Complete` frame
pub fn send_file(
    transport: &mut dyn Transport,
    source: &Path,
    target_size: u64,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
) -> Result<SyncStats> {
    send_file_with_manifest(transport, source, target_size, None, compress, compress_algo, compress_level)
}

/// Like [`send_file`] but accepts an optional pre-built manifest.
///
/// When `prebuilt` is `Some(manifest)`, the manifest is used as-is;
/// no file scanning or hashing is performed.  The caller must ensure
/// the manifest matches the file at `source`.
pub fn send_file_with_manifest(
    transport: &mut dyn Transport,
    source: &Path,
    target_size: u64,
    prebuilt: Option<super::proto::frame::FileInfo>,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
) -> Result<SyncStats> {
    let t0 = Instant::now();

    // Build manifest (or use pre-built)
    let manifest = if let Some(m) = prebuilt {
        m
    } else {
        build_file_manifest(source, target_size)?
    };
    let total_chunks = manifest.chunks.len();

    // Send FileManifest
    let frame = Frame::FileManifest(manifest.clone());
    let encoded = encode_frame(&frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;

    // Receive ChunkRequest
    let resp_buf = read_frame(transport)?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;

    let t_handshake = t0.elapsed();

    let requested_hashes = match resp_frame {
        Frame::ChunkRequest { chunk_hashes } => chunk_hashes,
        Frame::Complete { status: _ } => {
            // All chunks matched — no transfer needed
            return Ok(SyncStats {
                total_chunks,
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

    // Create compressor if compression is enabled
    let compressor: Option<Box<dyn Compressor>> = if compress {
        Some(compress::create_compressor(
            compress_algo,
            CompressionLevel::clamp(compress_algo, compress_level),
        ))
    } else {
        None
    };

    // Send requested chunks — encode each chunk and write to the transport.
    // The transport (especially QUIC) may buffer internally and defer the
    // actual send until the final `.flush()` to minimise expensive `block_on`
    // calls into the async runtime.
    let mut bytes_sent: u64 = 0;
    let mut batch_buf = Vec::with_capacity(8 * 1024 * 1024); // 8 MiB pre-alloc — avoid realloc on large chunks
    let t_prep = t0.elapsed();

    for hash in requested_hashes.iter() {
        let info = hash_to_chunk
            .get(hash)
            .with_context(|| format!("requested unknown chunk hash"))?;

        let start = info.offset as usize;
        let end = start + info.length as usize;
        let chunk_data = &src_data[start..end];

        if let Some(ref comp) = compressor {
            let compressed = comp.compress(chunk_data);
            let frame_len = 1 + 8 + 4 + 16 + compressed.len(); // tag+offset+len+hash+data
            bytes_sent += compressed.len() as u64;

            // Encode CompressedChunkData directly into batch_buf
            let len_bytes = (frame_len as u32).to_le_bytes();
            batch_buf.extend_from_slice(&len_bytes);
            batch_buf.push(0x12); // CompressedChunkData tag
            batch_buf.extend_from_slice(&info.offset.to_le_bytes());
            batch_buf.extend_from_slice(&info.length.to_le_bytes()); // uncompressed length
            batch_buf.extend_from_slice(&info.hash);
            batch_buf.extend_from_slice(&compressed);
        } else {
            let frame_len = 1 + 8 + 4 + 16 + info.length; // tag+offset+len+hash+data
            bytes_sent += info.length as u64;

            // Encode ChunkData directly into batch_buf — zero extra copies
            let len_bytes = (frame_len as u32).to_le_bytes();
            batch_buf.extend_from_slice(&len_bytes);
            batch_buf.push(0x04); // ChunkData tag
            batch_buf.extend_from_slice(&info.offset.to_le_bytes());
            batch_buf.extend_from_slice(&info.length.to_le_bytes());
            batch_buf.extend_from_slice(&info.hash);
            batch_buf.extend_from_slice(chunk_data);
        }

        // Send this chunk to the transport — the transport buffers
        // internally and only flushes on explicit `.flush()` or when
        // its internal buffer exceeds `flush_threshold`.
        transport.write_all(&batch_buf)?;
        batch_buf.clear();
    }

    // Final flush — triggers the actual send for buffered transports
    // (e.g. QUIC with flush_threshold=usize::MAX).
    transport.flush()?;
    let t_transfer = t0.elapsed();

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

    let t_finish = t0.elapsed();

    eprintln!("  send timing: handshake={:.3}ms  prep={:.3}ms  transfer={:.3}ms  finish={:.3}ms",
        t_handshake.as_secs_f64() * 1000.0,
        t_prep.as_secs_f64() * 1000.0,
        t_transfer.as_secs_f64() * 1000.0,
        t_finish.as_secs_f64() * 1000.0);

    Ok(SyncStats {
        total_chunks,
        missing_chunks: requested_hashes.len(),
        bytes_sent,
        total_bytes: manifest.size,
    })
}

/// Send a single file using multiple parallel transport streams.
///
/// Opens `num_streams` connections to the receiver and distributes
/// missing chunks across them for parallel transfer.
///
/// When `compress` is `true`, chunk data is compressed before sending
/// using `CompressedChunkData` frames.
///
/// # Protocol
///
/// - First stream is the **control stream**: carries manifest, chunk
///   request, and completion frames.
/// - All streams carry `ChunkData` (or `CompressedChunkData`) frames.
///   Each stream gets an approximately equal share of the missing chunks.
/// - The receiver must support parallel streams (capability `parallel`).
pub fn send_file_parallel(
    config: &TransportConfig,
    source: &Path,
    target_size: u64,
    num_streams: usize,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
) -> Result<SyncStats> {
    if num_streams == 0 {
        anyhow::bail!("num_streams must be > 0");
    }

    // Build manifest (once)
    let manifest = build_file_manifest(source, target_size)?;
    let total_chunks = manifest.chunks.len();

    // Memory-map source (once)
    let src_file = MappedFile::open(source)
        .with_context(|| format!("failed to mmap source: {}", source.display()))?;
    let src_data = src_file.as_slice();

    // Open all transport streams
    let mut streams: Vec<Box<dyn Transport>> = Vec::with_capacity(num_streams);
    for _i in 0..num_streams {
        let transport = open_transport(config)?;
        streams.push(transport);
    }
    // Split into control (index 0) and data (rest)
    let mut control = streams.remove(0);
    let mut data_streams = streams;

    // Send Hello on each stream
    for stream in &mut data_streams {
        let hello = Frame::Hello {
            version: 1,
            capabilities: vec!["native-v1".to_string(), "parallel".to_string()],
        };
        let encoded = encode_frame(&hello)?;
        stream.write_all(&encoded)?;
        stream.flush()?;
    }

    // Send FileManifest on control stream
    let frame = Frame::FileManifest(manifest.clone());
    let encoded = encode_frame(&frame)?;
    control.write_all(&encoded)?;
    control.flush()?;

    // Receive ChunkRequest on control stream
    let resp_buf = read_frame(&mut *control)?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;

    let requested_hashes = match resp_frame {
        Frame::ChunkRequest { chunk_hashes } => chunk_hashes,
        Frame::Complete { .. } => {
            // All chunks matched
            return Ok(SyncStats {
                total_chunks,
                missing_chunks: 0,
                bytes_sent: 0,
                total_bytes: manifest.size,
            });
        }
        other => {
            anyhow::bail!("unexpected response frame: {other}");
        }
    };

    let missing_count = requested_hashes.len();
    if missing_count == 0 {
        let complete = Frame::Complete { status: 0 };
        let encoded = encode_frame(&complete)?;
        control.write_all(&encoded)?;
        control.flush()?;
        return Ok(SyncStats {
            total_chunks,
            missing_chunks: 0,
            bytes_sent: 0,
            total_bytes: manifest.size,
        });
    }

    // Build hash → ChunkInfo map
    let hash_to_chunk: std::collections::HashMap<[u8; 16], &ChunkInfo> = manifest
        .chunks
        .iter()
        .map(|c| (c.hash, c))
        .collect();

    // Split requested chunks into batches (one per data stream)
    let chunk_slices: Vec<&[[u8; 16]]> = if data_streams.is_empty() {
        vec![&requested_hashes[..]]
    } else {
        let chunks_per_stream = (missing_count + data_streams.len() - 1) / data_streams.len();
        let mut slices = Vec::with_capacity(data_streams.len());
        let mut start = 0;
        for _ in 0..data_streams.len() {
            let end = (start + chunks_per_stream).min(missing_count);
            slices.push(&requested_hashes[start..end]);
            start = end;
        }
        slices
    };

    // Create shared compressor if compression is enabled
    let compressor: Option<Box<dyn Compressor + Sync>> = if compress {
        Some(compress::create_compressor(
            compress_algo,
            CompressionLevel::clamp(compress_algo, compress_level),
        ))
    } else {
        None
    };

    // Send chunks via each data stream — encode directly into a per-stream buffer
    let src_data_ref: &[u8] = &src_data;
    let results: Vec<Result<u64>> = data_streams
        .into_iter()
        .zip(chunk_slices)
        .map(|(mut stream, chunk_hashes)| {
            let mut bytes = 0u64;
            let mut stream_buf = Vec::with_capacity(8 * 1024 * 1024);
            for hash in chunk_hashes {
                let info = hash_to_chunk
                    .get(hash)
                    .ok_or_else(|| anyhow::anyhow!("unknown chunk hash"))?;

                let start = info.offset as usize;
                let end = start + info.length as usize;
                let data = &src_data_ref[start..end];

                if let Some(ref comp) = compressor {
                    let compressed = comp.compress(data);
                    let frame_len = 1 + 8 + 4 + 16 + compressed.len();
                    bytes += compressed.len() as u64;

                    stream_buf.extend_from_slice(&(frame_len as u32).to_le_bytes());
                    stream_buf.push(0x12);
                    stream_buf.extend_from_slice(&info.offset.to_le_bytes());
                    stream_buf.extend_from_slice(&info.length.to_le_bytes());
                    stream_buf.extend_from_slice(&info.hash);
                    stream_buf.extend_from_slice(&compressed);
                } else {
                    let frame_len = 1 + 8 + 4 + 16 + info.length;
                    bytes += info.length as u64;

                    stream_buf.extend_from_slice(&(frame_len as u32).to_le_bytes());
                    stream_buf.push(0x04);
                    stream_buf.extend_from_slice(&info.offset.to_le_bytes());
                    stream_buf.extend_from_slice(&info.length.to_le_bytes());
                    stream_buf.extend_from_slice(&info.hash);
                    stream_buf.extend_from_slice(data);
                }

                stream.write_all(&stream_buf)?;
                stream_buf.clear();
            }
            stream.flush()?;
            stream.close().ok();
            Ok(bytes)
        })
        .collect();

    let mut bytes_sent: u64 = 0;
    for r in results {
        bytes_sent += r?;
    }

    // Receive Complete on control stream
    let final_buf = read_frame(&mut *control)?;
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

    control.close().ok();

    Ok(SyncStats {
        total_chunks,
        missing_chunks: missing_count,
        bytes_sent,
        total_bytes: manifest.size,
    })
}

/// Open a transport connection based on configuration.
fn open_transport(config: &TransportConfig) -> Result<Box<dyn Transport>> {
    if config.tls {
        let transport = crate::transfer::transport::tls::TlsTransport::connect(
            &config.host,
            config.port,
            config.expected_fingerprint.as_deref(),
        )?;
        Ok(Box::new(transport))
    } else {
        let transport = crate::transfer::transport::tcp::TcpTransport::connect(
            &config.host,
            config.port,
            config.socket_buffer_size,
        )?;
        Ok(Box::new(transport))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_send_file_parallel_zero_streams() {
        let result = send_file_parallel(
            &TransportConfig::default(),
            Path::new("/nonexistent"),
            65536,
            0,
            false,
            CompressionAlgo::Lz4,
            1,
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("num_streams must be > 0"));
    }
}

