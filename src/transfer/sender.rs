//! Sending engine — orchestrates file scan, manifest exchange,
//! and chunk transfer over one or more parallel transport streams.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

use crate::compress::{self, CompressionAlgo, CompressionLevel, Compressor};
use crate::io::mmap_io::MappedFile;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::{ChunkInfo, FileInfo, Frame};
use crate::transfer::proto::manifest::build_file_manifest;
use crate::transfer::transport::{ConnType, Transport, TransportConfig};
use crate::transfer::workpool::WorkPool;
use crate::utils::progress::FileProgress;

use super::pipeline::SyncStats;

/// Outcome of sending a FileManifest and reading the receiver's response.
pub enum ManifestOutcome {
    /// Receiver needs these chunk hashes — send them.
    ChunksNeeded { hashes: Vec<[u8; 16]> },
    /// Receiver already has every chunk (Complete received immediately).
    AlreadyPresent,
}

/// Phase 1a: encode and write a FileManifest frame, then flush.
///
/// Use together with [`read_manifest_response`] when pipelining:
/// send the next file's manifest **before** reading the current
/// file's Complete so the receiver's response arrives during the
/// wait for the current frame.
pub fn write_manifest_frame(transport: &mut dyn Transport, manifest: &FileInfo) -> Result<()> {
    let frame = Frame::FileManifest(manifest.clone());
    let encoded = encode_frame(&frame)?;
    transport.write_all(&encoded)?;
    transport.flush()?;
    Ok(())
}

/// Phase 1b: read the receiver's response after a manifest was
/// written via [`write_manifest_frame`].
///
/// Returns the hashes the receiver needs, or `AlreadyPresent` if
/// every chunk was already on the far side.
pub fn read_manifest_response(transport: &mut dyn Transport) -> Result<ManifestOutcome> {
    let resp_buf = read_frame(transport)?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;

    match resp_frame {
        Frame::ChunkRequest { chunk_hashes } => Ok(ManifestOutcome::ChunksNeeded {
            hashes: chunk_hashes,
        }),
        Frame::Complete { status: _ } => Ok(ManifestOutcome::AlreadyPresent),
        other => {
            anyhow::bail!("unexpected response frame: {other}");
        }
    }
}

/// Convenience: write manifest + read response in one call.
///
/// Equivalent to [`write_manifest_frame`] followed by
/// [`read_manifest_response`].  Use this for non-pipelined paths.
pub fn send_manifest_read_request(
    transport: &mut dyn Transport,
    manifest: &FileInfo,
) -> Result<ManifestOutcome> {
    write_manifest_frame(transport, manifest)?;
    read_manifest_response(transport)
}

/// Phase 2: send chunk-data frames for every hash in `requested_hashes`.
///
/// Memory-maps `source`, compresses if configured, writes each chunk
/// as a single buffer (wire header + payload), and flushes at the end.
// One argument over the limit; bundling them into a struct would only move
// the same eight values around at every call site.
#[expect(clippy::too_many_arguments)]
pub fn send_chunks(
    transport: &mut dyn Transport,
    source: &Path,
    manifest: &FileInfo,
    requested_hashes: &[[u8; 16]],
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
    progress: Option<&FileProgress>,
) -> Result<u64> {
    use std::os::unix::fs::FileExt;
    use std::os::unix::io::AsRawFd;

    // Build hash → ChunkInfo map for fast lookup
    let hash_to_chunk: std::collections::HashMap<[u8; 16], &ChunkInfo> =
        manifest.chunks.iter().map(|c| (c.hash, c)).collect();

    // Open file for positional reads (no mmap — avoids filling page cache).
    let file = std::fs::File::open(source)
        .with_context(|| format!("failed to open source: {}", source.display()))?;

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

    for hash in requested_hashes.iter() {
        let info = hash_to_chunk
            .get(hash)
            .with_context(|| "requested unknown chunk hash".to_string())?;

        // Read exactly one chunk from disk — avoids mapping the entire file.
        let mut chunk_data = vec![0u8; info.length as usize];
        file.read_at(&mut chunk_data, info.offset)
            .with_context(|| format!("failed to read chunk at offset {}", info.offset))?;

        // Drop this file region from kernel page cache immediately.
        unsafe {
            libc::posix_fadvise(
                file.as_raw_fd(),
                info.offset as i64,
                info.length as i64,
                libc::POSIX_FADV_DONTNEED,
            );
        }

        if let Some(ref comp) = compressor {
            let compressed = comp.compress(&chunk_data);
            let frame_len = 1 + 8 + 4 + 16 + compressed.len();
            bytes_sent += compressed.len() as u64;

            let mut buf = Vec::with_capacity(33 + compressed.len());
            buf.extend_from_slice(&(frame_len as u32).to_le_bytes());
            buf.push(0x12); // CompressedChunkData tag
            buf.extend_from_slice(&info.offset.to_le_bytes());
            buf.extend_from_slice(&info.length.to_le_bytes());
            buf.extend_from_slice(&info.hash);
            buf.extend_from_slice(&compressed);
            transport.write_all(&buf)?;

            if let Some(p) = progress {
                p.update(info.length as u64);
            }
        } else {
            let frame_len = 1 + 8 + 4 + 16 + info.length;
            bytes_sent += info.length as u64;

            let mut buf = Vec::with_capacity(33 + info.length as usize);
            buf.extend_from_slice(&frame_len.to_le_bytes());
            buf.push(0x04); // ChunkData tag
            buf.extend_from_slice(&info.offset.to_le_bytes());
            buf.extend_from_slice(&info.length.to_le_bytes());
            buf.extend_from_slice(&info.hash);
            buf.extend_from_slice(&chunk_data);
            transport.write_all(&buf)?;
            if let Some(p) = progress {
                p.update(info.length as u64);
            }
        }
    }

    transport.flush()?;
    Ok(bytes_sent)
}

/// Phase 3: read the receiver's Complete frame after sending chunks.
pub fn read_complete(transport: &mut dyn Transport) -> Result<()> {
    let final_buf = read_frame(transport)?;
    let (final_frame, _) = decode_frame(&final_buf)?;
    match final_frame {
        Frame::Complete { status } => {
            if status != 0 {
                anyhow::bail!("receiver reported error status: {status}");
            }
            Ok(())
        }
        other => anyhow::bail!("expected Complete, got: {other}"),
    }
}

/// Read the pipelined response after sending the next file's manifest.
///
/// Called after [`read_complete`] when the current file's chunks were
/// sent and the next file's manifest was already written to the wire.
/// The receiver's ChunkRequest (or Complete) for the next file is
/// already in the TCP receive buffer, so this read is non-blocking
/// in practice.
pub fn read_pipelined_response(transport: &mut dyn Transport) -> Result<ManifestOutcome> {
    let resp_buf = read_frame(transport)?;
    let (resp_frame, _) = decode_frame(&resp_buf)?;
    match resp_frame {
        Frame::ChunkRequest { chunk_hashes } => Ok(ManifestOutcome::ChunksNeeded {
            hashes: chunk_hashes,
        }),
        Frame::Complete { status: _ } => Ok(ManifestOutcome::AlreadyPresent),
        other => {
            anyhow::bail!("unexpected pipelined response frame: {other}");
        }
    }
}

// ── Convenience wrappers (non-pipelined) ─────────────────────────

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
/// `progress` — optional per-file progress reporter (shown when `-P`
/// is active).  Pass `None` to disable progress for this file.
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
    progress: Option<&FileProgress>,
) -> Result<SyncStats> {
    send_file_with_manifest(
        transport,
        source,
        target_size,
        None,
        compress,
        compress_algo,
        compress_level,
        progress,
    )
}

/// Like [`send_file`] but accepts an optional pre-built manifest.
///
/// When `prebuilt` is `Some(manifest)`, the manifest is used as-is;
/// no file scanning or hashing is performed.  The caller must ensure
/// the manifest matches the file at `source`.
// Same eight-value signature as [`send_chunks`]; a params struct would buy
// nothing at the two call sites.
#[expect(clippy::too_many_arguments)]
pub fn send_file_with_manifest(
    transport: &mut dyn Transport,
    source: &Path,
    target_size: u64,
    prebuilt: Option<super::proto::frame::FileInfo>,
    compress: bool,
    compress_algo: CompressionAlgo,
    compress_level: u8,
    progress: Option<&FileProgress>,
) -> Result<SyncStats> {
    // Build manifest (or use pre-built)
    let manifest = if let Some(m) = prebuilt {
        m
    } else {
        build_file_manifest(source, target_size)?
    };
    let total_chunks = manifest.chunks.len();

    // ── Inline data for single-chunk files ──────────────────────
    //
    // When a file fits in one chunk, read its data now and embed it
    // in the FileManifest frame.  The receiver then has everything it
    // needs without a ChunkRequest→ChunkData round trip.
    //
    // Compression is incompatible with inlining because compression
    // happens per-chunk and the compressor hasn't been created yet.
    let mut manifest = manifest;
    let inline_data: bool = total_chunks == 1 && !compress;
    if inline_data {
        let src_file = MappedFile::open(source)
            .with_context(|| format!("failed to mmap source: {}", source.display()))?;
        let src_data = src_file.as_slice();
        let chunk_len = manifest.chunks[0].length;
        let chunk_off = manifest.chunks[0].offset;
        let start = chunk_off as usize;
        let end = start + chunk_len as usize;
        manifest.chunks[0].data = Some(src_data[start..end].to_vec());
        if let Some(p) = progress {
            p.update(chunk_len as u64);
        }
    }

    // Phase 1: send manifest, read request
    let outcome = send_manifest_read_request(transport, &manifest)?;
    let requested_hashes = match outcome {
        ManifestOutcome::ChunksNeeded { hashes } => hashes,
        ManifestOutcome::AlreadyPresent => {
            return Ok(SyncStats {
                total_chunks,
                missing_chunks: 0,
                bytes_sent: if inline_data { manifest.size } else { 0 },
                total_bytes: manifest.size,
            });
        }
    };

    // Phase 2: send chunks
    let bytes_sent = send_chunks(
        transport,
        source,
        &manifest,
        &requested_hashes,
        compress,
        compress_algo,
        compress_level,
        progress,
    )?;

    // Phase 3: read Complete
    read_complete(transport)?;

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
/// - Each data stream runs on its own OS thread (`std::thread::scope`)
///   for true parallelism — essential for QUIC (separate crypto contexts)
///   and for overlapping compression with I/O.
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

    // Send Hello on each data stream
    for stream in &mut data_streams {
        let hello = Frame::Hello {
            version: crate::transfer::proto::frame::PROTOCOL_VERSION,
            capabilities: vec![
                "native-v1".to_string(),
                "mothcdc".to_string(),
                "parallel".to_string(),
            ],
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
            // All chunks matched — nothing to transfer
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

    // Build hash → ChunkInfo map (borrowed by all threads)
    let hash_to_chunk: std::collections::HashMap<[u8; 16], &ChunkInfo> =
        manifest.chunks.iter().map(|c| (c.hash, c)).collect();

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

    // ── Work pool for CPU-bound compression ────────────────────
    // Created even when compression is disabled (harmless, unused)
    // to keep the code path uniform.  Size = available parallelism.
    // Pool tasks create their own compressor (stateless, cheap).
    let num_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let pool = WorkPool::new(num_workers);
    // ─────────────────────────────────────────────────────────────

    // ── Parallel send via thread::scope ─────────────────────────
    // Each data stream runs on its own OS thread.  `stream` and
    // `chunk_hashes` are moved into the closure; shared read-only data
    // (`src_data`, `hash_to_chunk`) is borrowed via references (Copy).
    let num_data = data_streams.len();
    let src = src_data; // `&[u8]` — Copy
    let hash_map = &hash_to_chunk;
    let pool_ref = &pool; // `&WorkPool` — Copy
    let results: Vec<Result<u64>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(num_data);
        for (mut stream, chunk_hashes) in data_streams.into_iter().zip(chunk_slices) {
            let handle = s.spawn(move || {
                let mut bytes = 0u64;
                for hash in chunk_hashes {
                    let info = hash_map
                        .get(hash)
                        .ok_or_else(|| anyhow::anyhow!("unknown chunk hash"))?;

                    let start = info.offset as usize;
                    let end = start + info.length as usize;
                    let data = &src[start..end];

                    if compress {
                        // Offload compression to the shared work pool.
                        // Compressor is stateless — create per task.
                        let chunk_owned = data.to_vec();
                        let algo = compress_algo;
                        let level = compress_level;
                        let rx = pool_ref
                            .execute(move || {
                                let comp = compress::create_compressor(
                                    algo,
                                    CompressionLevel::clamp(algo, level),
                                );
                                comp.compress(&chunk_owned)
                            })
                            .context("compress pool submit failed")?;
                        let compressed = rx.recv().context("compress pool result failed")?;
                        let frame_len = 1 + 8 + 4 + 16 + compressed.len();
                        bytes += compressed.len() as u64;

                        let mut hdr = [0u8; 33];
                        hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
                        hdr[4] = 0x12;
                        hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
                        hdr[13..17].copy_from_slice(&info.length.to_le_bytes());
                        hdr[17..33].copy_from_slice(&info.hash);

                        stream.write_all(&hdr)?;
                        stream.write_all(&compressed)?;
                    } else {
                        let frame_len = 1 + 8 + 4 + 16 + info.length;
                        bytes += info.length as u64;

                        let mut hdr = [0u8; 33];
                        hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
                        hdr[4] = 0x04;
                        hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
                        hdr[13..17].copy_from_slice(&info.length.to_le_bytes());
                        hdr[17..33].copy_from_slice(&info.hash);

                        stream.write_all(&hdr)?;
                        stream.write_all(data)?;
                    }
                }
                stream.flush()?;
                stream.close().ok();
                Ok::<_, anyhow::Error>(bytes)
            });
            handles.push(handle);
        }
        // Collect results, joining threads
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    // Aggregate bytes from all threads
    let mut bytes_sent: u64 = 0;
    for r in &results {
        bytes_sent += r.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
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
    match config.conn_type {
        ConnType::Quic => {
            let quic_cfg = config
                .quic_config
                .context("QUIC config required for ConnType::Quic")?;
            let transport = crate::transfer::transport::quic::QuicTransport::connect(
                &config.host,
                config.port,
                config.expected_fingerprint.as_deref(),
                &quic_cfg,
            )?;
            Ok(Box::new(transport))
        }
        ConnType::Tls => {
            let transport = crate::transfer::transport::tls::TlsTransport::connect(
                &config.host,
                config.port,
                config.expected_fingerprint.as_deref(),
            )?;
            Ok(Box::new(transport))
        }
        ConnType::Tcp => {
            let transport = crate::transfer::transport::tcp::TcpTransport::connect(
                &config.host,
                config.port,
                config.socket_buffer_size,
            )?;
            Ok(Box::new(transport))
        }
    }
}

/// Read a complete frame from a transport.
/// Reads the 4-byte length prefix, then the payload.
fn read_frame(transport: &mut dyn Transport) -> Result<Vec<u8>> {
    crate::transfer::proto::codec::read_frame(transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Duration;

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
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("num_streams must be > 0"));
    }

    /// Integration test: parallel TCP loopback with 2 connections.
    ///
    /// Protocol (matches `send_file_parallel`):
    /// - num_streams = 2: control + 1 data stream
    /// - Control: FileManifest → ChunkRequest → Complete
    /// - Data: Hello → ChunkData (×N)
    #[test]
    fn test_parallel_tcp_loopback() {
        let _ = rustls::crypto::ring::default_provider().install_default();

        let dir = std::env::temp_dir().join("prsync-parallel-test");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");
        // Data with no periodicity < chunk size so each chunk has unique hash
        let data: Vec<u8> = (0..512u64 * 1024)
            .map(|i| (i.wrapping_mul(0x9e3779b97f4a7c15) >> 40) as u8)
            .collect();
        std::fs::write(&src, &data).unwrap();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();

        let dst_clone = dst.clone();
        let server = std::thread::spawn(move || {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().unwrap().port();
            ready_tx.send(port).expect("send port");

            let (s1, _) = listener.accept().expect("accept1");
            let (s2, _) = listener.accept().expect("accept2");
            s1.set_nodelay(true).ok();
            s2.set_nodelay(true).ok();
            let mut t1 = crate::transfer::transport::tcp::TcpTransport::from_stream(s1);
            let mut t2 = crate::transfer::transport::tcp::TcpTransport::from_stream(s2);

            // Data stream: Hello
            let hbuf = crate::transfer::proto::codec::read_frame(&mut t2).expect("read hello");
            let (hf, _) = crate::transfer::proto::codec::decode_frame(&hbuf).expect("decode hello");
            assert!(matches!(hf, Frame::Hello { .. }));

            // Control: FileManifest
            let mbuf = crate::transfer::proto::codec::read_frame(&mut t1).expect("read manifest");
            let (mf, _) =
                crate::transfer::proto::codec::decode_frame(&mbuf).expect("decode manifest");
            let manifest = match mf {
                Frame::FileManifest(info) => info,
                other => panic!("expected FileManifest, got {other}"),
            };

            // Control: ChunkRequest with all hashes
            let hashes: Vec<[u8; 16]> = manifest.chunks.iter().map(|c| c.hash).collect();
            let req = Frame::ChunkRequest {
                chunk_hashes: hashes,
            };
            let re = crate::transfer::proto::codec::encode_frame(&req).expect("encode req");
            t1.write_all(&re).expect("write req");
            t1.flush().expect("flush req");

            // Data stream: read ChunkData frames
            let mut received: Vec<(ChunkInfo, Vec<u8>)> = Vec::new();
            loop {
                let buf = match crate::transfer::proto::codec::read_frame(&mut t2) {
                    Ok(b) => b,
                    Err(_) => break,
                };
                let (frame, _) =
                    crate::transfer::proto::codec::decode_frame(&buf).expect("decode data");
                match frame {
                    Frame::ChunkData {
                        offset,
                        length,
                        hash,
                        data,
                    } => {
                        received.push((
                            ChunkInfo {
                                offset,
                                length,
                                hash,
                                data: None,
                            },
                            data,
                        ));
                    }
                    Frame::Complete { .. } => break,
                    Frame::Error { code, message } => panic!("Error({code}): {message}"),
                    _ => {}
                }
            }
            assert_eq!(
                received.len(),
                manifest.chunks.len(),
                "chunk count mismatch"
            );

            // Reconstruct file from chunks
            {
                use std::io::Write;
                let mut out = std::fs::File::create(&dst_clone).expect("create");
                out.write_all(&vec![0u8; manifest.size as usize])
                    .expect("write");
            }
            for (chunk_info, chunk_data) in &received {
                use std::io::{Seek, Write};
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&dst_clone)
                    .expect("open");
                f.seek(std::io::SeekFrom::Start(chunk_info.offset))
                    .expect("seek");
                f.write_all(chunk_data).expect("write");
            }

            // Control: send Complete
            let complete = Frame::Complete { status: 0 };
            let ce =
                crate::transfer::proto::codec::encode_frame(&complete).expect("encode complete");
            t1.write_all(&ce).expect("write complete");
            t1.flush().expect("flush complete");
        });

        // Client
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
