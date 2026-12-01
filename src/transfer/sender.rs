//! Sending engine — orchestrates file scan, manifest exchange,
//! and chunk transfer over one or more parallel transport streams.

use std::io::{IoSlice, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::compress::{self, CompressionAlgo, CompressionLevel, Compressor};
use crate::io::mmap_io::MappedFile;
use crate::transfer::proto::codec::{decode_frame, encode_frame};
use crate::transfer::proto::frame::{ChunkInfo, Frame};
use crate::transfer::proto::manifest::build_file_manifest;
use crate::transfer::transport::{ConnType, Transport, TransportConfig};
use crate::transfer::workpool::WorkPool;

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
    //
    // Uses write_vectored to avoid copying chunk_data into batch_buf:
    // the header (33 bytes) is built on the stack, then sent alongside
    // the data slice in a single writev syscall.
    let mut bytes_sent: u64 = 0;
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

            // Build header on stack (33 bytes) and send via two write_all
            // calls to avoid memcpy into a staging buffer.  write_vectored
            // is not used because TcpTransport does not override the
            // default (which may return short writes on the second buffer).
            let mut hdr = [0u8; 33];
            hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
            hdr[4] = 0x12; // CompressedChunkData tag
            hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
            hdr[13..17].copy_from_slice(&info.length.to_le_bytes()); // uncompressed
            hdr[17..33].copy_from_slice(&info.hash);

            transport.write_all(&hdr)?;
            transport.write_all(&compressed)?;
        } else {
            let frame_len = 1 + 8 + 4 + 16 + info.length; // tag+offset+len+hash+data
            bytes_sent += info.length as u64;

            let mut hdr = [0u8; 33];
            hdr[..4].copy_from_slice(&(frame_len as u32).to_le_bytes());
            hdr[4] = 0x04; // ChunkData tag
            hdr[5..13].copy_from_slice(&info.offset.to_le_bytes());
            hdr[13..17].copy_from_slice(&info.length.to_le_bytes());
            hdr[17..33].copy_from_slice(&info.hash);

            transport.write_all(&hdr)?;
            transport.write_all(chunk_data)?;
        }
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

    // Create shared compressor if compression is enabled.
    // Wrapped in Arc for shared ownership across pool tasks.
    let compressor: Option<Arc<dyn Compressor + Sync>> = if compress {
        Some(Arc::new(compress::create_compressor(
            compress_algo,
            CompressionLevel::clamp(compress_algo, compress_level),
        )))
    } else {
        None
    };

    // ── Work pool for CPU-bound compression ────────────────────
    // Created even when compression is disabled (harmless, unused)
    // to keep the code path uniform.  Size = available parallelism.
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
    let src = &src_data[..];    // `&[u8]` — Copy
    let hash_map = &hash_to_chunk;
    let pool_ref = &pool;       // `&WorkPool` — Copy
    let results: Vec<Result<u64>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(num_data);
        for (mut stream, chunk_hashes) in data_streams.into_iter().zip(chunk_slices) {
            let comp_clone = compressor.clone(); // Option<Arc<...>>
            let handle = s.spawn(move || {
                let mut bytes = 0u64;
                for hash in chunk_hashes {
                    let info = hash_map
                        .get(hash)
                        .ok_or_else(|| anyhow::anyhow!("unknown chunk hash"))?;

                    let start = info.offset as usize;
                    let end = start + info.length as usize;
                    let data = &src[start..end];

                    if let Some(ref comp_arc) = comp_clone {
                        // Offload compression to the shared work pool.
                        // Copy chunk data to owned Vec for 'static lifetime.
                        let chunk_owned = data.to_vec();
                        let c = Arc::clone(comp_arc); // Arc<dyn Compressor + Sync>
                        let rx = pool_ref
                            .execute(move || c.compress(&chunk_owned))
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
            let quic_cfg = config.quic_config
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
    use std::net::TcpListener;
    use std::sync::mpsc;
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
        assert!(result.unwrap_err().to_string().contains("num_streams must be > 0"));
    }

    /// Integration test: parallel TCP loopback with 2 connections.
    ///
    /// Protocol:
    /// 1. Server starts listening on a thread.
    /// 2. Client calls `send_file_parallel` which opens N connections
    ///    via `open_transport` (calls `TcpTransport::connect` internally).
    /// 3. Server accepts all N connections, reads Hello + manifest,
    ///    then calls `receive_file_parallel`.
    /// 4. After transfer completes, verify file integrity.
    #[test]
    fn test_parallel_tcp_loopback() {
        let _ = rustls::crypto::ring::default_provider().install_default();

        // Create a temporary source file
        let dir = std::env::temp_dir().join("prsync-parallel-test");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");
        let data = vec![42u8; 512 * 1024]; // 512 KiB
        std::fs::write(&src, &data).unwrap();

        let port: u16 = 18900;
        let addr = format!("127.0.0.1:{port}");

        // Channel to signal server is ready
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();

        // Start server thread
        let dst_clone = dst.clone();
        let server = std::thread::spawn(move || {
            let listener = TcpListener::bind(&addr).unwrap();
            listener.set_nonblocking(false).unwrap();
            // Signal that we're listening
            ready_tx.send(()).unwrap();

            // Accept 2 connections as they arrive
            let (s1, _) = listener.accept().unwrap();
            let (s2, _) = listener.accept().unwrap();
            s1.set_nodelay(true).ok();
            s2.set_nodelay(true).ok();
            let t1 = crate::transfer::transport::tcp::TcpTransport::from_stream(s1);
            let t2 = crate::transfer::transport::tcp::TcpTransport::from_stream(s2);
            let mut transports: Vec<Box<dyn Transport>> = vec![
                Box::new(t1) as Box<dyn Transport>,
                Box::new(t2) as Box<dyn Transport>,
            ];

            // Receive manifest on control (first transport)
            let manifest_buf = read_frame(&mut *transports[0]).unwrap();
            let (frame, _) = decode_frame(&manifest_buf).unwrap();
            let manifest = match frame {
                Frame::FileManifest(info) => info,
                _ => panic!("expected FileManifest"),
            };

            // Read Hello frames from data transports
            for t in &mut transports[1..] {
                let hbuf = read_frame(&mut **t).unwrap();
                let (hf, _) = decode_frame(&hbuf).unwrap();
                match hf {
                    Frame::Hello { .. } => {}
                    _ => panic!("expected Hello on data stream"),
                }
            }

            // Receive file in parallel
            let stats = crate::transfer::receiver::receive_file_parallel(
                transports,
                &dst_clone,
                &manifest,
                false, // no compression
                CompressionAlgo::Lz4,
                1,
            ).unwrap();

            assert_eq!(stats.total_chunks, stats.missing_chunks);
        });

        // Wait for server to be ready
        ready_rx.recv().unwrap();
        // Small delay to ensure listener is fully in accept()
        std::thread::sleep(Duration::from_millis(50));

        // Build TransportConfig for 2 streams
        // send_file_parallel will open connections via open_transport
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

        let target_size = 64 * 1024; // 64 KiB chunks
        let stats = send_file_parallel(
            &config,
            &src,
            target_size,
            2,
            false,
            CompressionAlgo::Lz4,
            1,
        ).unwrap();

        assert!(stats.bytes_sent > 0);
        assert_eq!(stats.total_chunks, stats.missing_chunks);

        server.join().unwrap();

        // Verify destination file matches source
        let received = std::fs::read(&dst).unwrap();
        assert_eq!(received, data, "received file does not match source");

        // Cleanup
        let _ = std::fs::remove_dir_all(&dir);
    }
}

