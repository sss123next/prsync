//! Wire protocol frame types.
//!
//! Each frame has a one-byte tag followed by a type-specific payload.
//! The codec wraps these with a length prefix for transport.

use std::fmt;

/// Protocol version.
///
/// v1 = FastCDC-based chunking (legacy).
/// v2 = MothCDC-based chunking (MinCDC + caterpillar coalescing).
pub const PROTOCOL_VERSION: u32 = 2;

/// Frame tag byte — identifies the frame type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameTag {
    Hello = 0x01,
    FileManifest = 0x02,
    ChunkRequest = 0x03,
    ChunkData = 0x04,
    ChunkMissing = 0x05,
    Complete = 0x06,
    Error = 0x07,
    Progress = 0x08,
    Cancel = 0x09,
    KeepAlive = 0x0A,
    Stats = 0x0B,
    Resume = 0x0C,
    ManifestAck = 0x0D,
    DirEntry = 0x0E,
    Symlink = 0x0F,
    Delete = 0x10,
    EndOfTree = 0x11,
    /// Chunk data compressed with zstd/lz4.
    CompressedChunkData = 0x12,
    /// Auto-negotiation: CPU benchmarks + capabilities + link speed.
    Negotiate = 0x13,
    /// Hard link reference.
    HardLink = 0x14,
    /// Batch file list (sender → receiver): all manifests at once.
    BatchFileList = 0x15,
    /// Batch response (receiver → sender): per-file Complete or ChunkRequest.
    BatchFileResponse = 0x16,
    /// Tiny file batch: packed {path, mode, mtime, data} entries.
    TinyBatch = 0x17,
    /// Lightweight directory batch (sender → receiver): path + mtime + size + mode only.
    DirBatch = 0x18,
    /// Response to DirBatch (receiver → sender): one bool per entry (true = changed).
    DirBatchResponse = 0x19,
    /// Special file (`-D`): char device, block device, or FIFO.
    SpecialFile = 0x1A,
}

impl FrameTag {
    /// Create a frame tag from a byte. Returns `None` for invalid tags.
    #[must_use]
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0x01 => Some(Self::Hello),
            0x02 => Some(Self::FileManifest),
            0x03 => Some(Self::ChunkRequest),
            0x04 => Some(Self::ChunkData),
            0x05 => Some(Self::ChunkMissing),
            0x06 => Some(Self::Complete),
            0x07 => Some(Self::Error),
            0x08 => Some(Self::Progress),
            0x09 => Some(Self::Cancel),
            0x0A => Some(Self::KeepAlive),
            0x0B => Some(Self::Stats),
            0x0C => Some(Self::Resume),
            0x0D => Some(Self::ManifestAck),
            0x0E => Some(Self::DirEntry),
            0x0F => Some(Self::Symlink),
            0x10 => Some(Self::Delete),
            0x11 => Some(Self::EndOfTree),
            0x12 => Some(Self::CompressedChunkData),
            0x13 => Some(Self::Negotiate),
            0x14 => Some(Self::HardLink),
            0x15 => Some(Self::BatchFileList),
            0x16 => Some(Self::BatchFileResponse),
            0x17 => Some(Self::TinyBatch),
            0x18 => Some(Self::DirBatch),
            0x19 => Some(Self::DirBatchResponse),
            0x1A => Some(Self::SpecialFile),
            _ => None,
        }
    }

    /// Convert to byte.
    #[must_use]
    pub const fn to_byte(self) -> u8 {
        self as u8
    }
}

/// A chunk hash entry for manifest exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkInfo {
    /// Offset in the source file.
    pub offset: u64,
    /// Chunk length in bytes.
    pub length: u32,
    /// xxh128 hash of chunk content.
    pub hash: [u8; 16],
    /// Optional inline chunk data.
    ///
    /// When `Some`, the chunk content is embedded directly in the
    /// FileManifest frame, eliminating the ChunkRequest→ChunkData
    /// round trip.  Set by the sender for single-chunk files;
    /// the receiver uses this data instead of requesting it.
    pub data: Option<Vec<u8>>,
}

/// File metadata for manifest exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    /// Relative path from sync root.
    pub path: String,
    /// File size in bytes.
    pub size: u64,
    /// Modification time (UNIX timestamp in seconds).
    pub mtime: u64,
    /// Unix permission bits.
    pub mode: u32,
    /// Chunk target size used by the sender when building this
    /// manifest (0 = unknown / legacy sender).  The receiver uses
    /// this to re-chunk local files with the same target size,
    /// ensuring MothCDC produces identical boundaries for identical
    /// content.
    pub chunk_target: u32,
    /// Chunk list.
    pub chunks: Vec<ChunkInfo>,
    /// Extended attributes (name → value pairs).
    ///
    /// Populated when the sender uses `-X`/`--xattrs`; the receiver
    /// applies these after the file content is written.
    pub xattrs: Vec<(String, Vec<u8>)>,
}

/// A single entry in a [`BatchFileResponse`].
///
/// For each file in the batch, the receiver responds with either
/// `Complete` (all chunks already present) or `ChunkRequest` (list
/// of needed chunk hashes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchEntry {
    /// File is already complete on the receiver side.
    Complete { status: u32 },
    /// Receiver needs these chunk hashes.
    ChunkRequest { chunk_hashes: Vec<[u8; 16]> },
}

/// Wire protocol frame — all types.
#[derive(Debug, Clone)]
pub enum Frame {
    /// Connection handshake.
    Hello {
        version: u32,
        capabilities: Vec<String>,
    },
    /// File metadata and chunk index (sender → receiver).
    FileManifest(FileInfo),
    /// Request missing chunks by hash (receiver → sender).
    ChunkRequest { chunk_hashes: Vec<[u8; 16]> },
    /// Chunk data payload (sender → receiver).
    ChunkData {
        offset: u64,
        length: u32,
        hash: [u8; 16],
        data: Vec<u8>,
    },
    /// A chunk that could not be matched in the receiver.
    ChunkMissing { hash: [u8; 16] },
    /// Transfer complete with status code.
    Complete { status: u32 },
    /// Protocol error.
    Error { code: u32, message: String },
    /// Progress update.
    Progress {
        bytes_transferred: u64,
        total_bytes: u64,
    },
    /// Cancel the transfer.
    Cancel { reason: String },
    /// Connection keepalive (no payload).
    KeepAlive,
    /// Transfer statistics (sender → receiver).
    Stats {
        total_files: u32,
        total_bytes: u64,
        elapsed_secs: f64,
    },
    /// Resume from a checkpoint offset.
    Resume {
        checkpoint_offset: u64,
        file_hash: [u8; 16],
    },
    /// Acknowledge manifest receipt.
    ManifestAck { file_count: u32 },
    /// Directory entry (sender → receiver).
    ///
    /// Emitted once per directory so the receiver can mirror its
    /// existence (empty directories included), mode and mtime.  The
    /// receiver defers applying mode/mtime until the whole tree has
    /// arrived — writing children refreshes the parent's mtime.
    DirEntry { path: String, mode: u32, mtime: u64 },
    /// Symlink entry.
    Symlink { path: String, target: String },
    /// Hard link: link `path` to `link_target` (already transferred file).
    HardLink { path: String, link_target: String },
    /// Delete extraneous file.
    Delete { path: String },
    /// End of directory tree marker.
    EndOfTree,
    /// Chunk data compressed with zstd/lz4.
    CompressedChunkData {
        offset: u64,
        /// Uncompressed chunk length.
        uncompressed_length: u32,
        /// Hash of the uncompressed data.
        hash: [u8; 16],
        /// Compressed chunk payload.
        compressed_data: Vec<u8>,
    },
    /// Auto-negotiation payload (↔).
    Negotiate {
        /// Protocol version.
        version: u32,
        /// Available CPU cores.
        cpu_cores: u32,
        /// xxh128 hash throughput (MB/s).
        hash_xxh128_mbps: f64,
        /// blake3 hash throughput (MB/s).
        hash_blake3_mbps: f64,
        /// zstd -1 compress throughput (MB/s).
        compress_zstd_mbps: f64,
        /// zstd -1 decompress throughput (MB/s).
        decompress_zstd_mbps: f64,
        /// lz4 compress throughput (MB/s).
        compress_lz4_mbps: f64,
        /// lz4 decompress throughput (MB/s).
        decompress_lz4_mbps: f64,
        /// Detected (or user-specified) link speed (Mbps).
        link_speed_mbps: f64,
    },
    /// Batch file list: all manifests at once (sender → receiver).
    BatchFileList { files: Vec<FileInfo> },
    /// Batch response: per-file Complete or ChunkRequest (receiver → sender).
    BatchFileResponse { results: Vec<BatchEntry> },
    /// Batch of tiny files (sender → receiver): packed {path, mode, mtime, data}.
    ///
    /// Files below [`TINY_THRESHOLD`] bytes are sent in this frame
    /// instead of going through chunked transfer, avoiding per-file
    /// mmap/hash/fsync syscall overhead.
    TinyBatch { files: Vec<TinyEntry> },
    /// Lightweight directory listing (sender → receiver): metadata only, no content.
    DirBatch { entries: Vec<DirBatchEntry> },
    /// Response to DirBatch (receiver → sender).
    DirBatchResponse {
        /// One bool per entry: `true` = file is changed or absent, needs transfer.
        changed: Vec<bool>,
    },
    /// A special file (`-D`): character device, block device, or FIFO.
    ///
    /// Content is never transferred — only the node type, permission
    /// bits, mtime, and device numbers are carried so the receiver can
    /// recreate the node with `mknod`/`mkfifo`.
    SpecialFile {
        path: String,
        /// Encoded [`SpecialKind`] (`1`=char, `2`=block, `3`=fifo).
        kind: u8,
        /// Unix permission bits (masked by the sender).
        mode: u32,
        /// Modification time (UNIX timestamp in seconds).
        mtime: u64,
        /// Raw `st_rdev`; zero for FIFOs.
        rdev: u64,
    },
}

/// The kind of a [`Frame::SpecialFile`] node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SpecialKind {
    Char = 1,
    Block = 2,
    Fifo = 3,
}

impl SpecialKind {
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_u8(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Char),
            2 => Some(Self::Block),
            3 => Some(Self::Fifo),
            _ => None,
        }
    }

    /// Classify a file from its stat metadata. Returns `None` for
    /// regular files, directories, symlinks, and sockets (which are
    /// never transferred).
    #[cfg(unix)]
    #[must_use]
    pub fn from_metadata(md: &std::fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::FileTypeExt;
        let ft = md.file_type();
        if ft.is_char_device() {
            Some(Self::Char)
        } else if ft.is_block_device() {
            Some(Self::Block)
        } else if ft.is_fifo() {
            Some(Self::Fifo)
        } else {
            None
        }
    }

    #[cfg(not(unix))]
    #[must_use]
    pub fn from_metadata(_md: &std::fs::Metadata) -> Option<Self> {
        None
    }
}

/// Threshold for tiny file batching — files at or below this size
/// are packed into [`Frame::TinyBatch`] instead of the normal
/// chunked protocol.
pub const TINY_THRESHOLD: u64 = 4096;

/// A single file entry in a [`Frame::TinyBatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TinyEntry {
    /// Relative path from sync root.
    pub path: String,
    /// Unix permission bits.
    pub mode: u32,
    /// Modification time (UNIX epoch seconds).
    pub mtime: u64,
    /// Full file content (≤ TINY_THRESHOLD bytes).
    pub data: Vec<u8>,
}

/// A single file entry in a [`Frame::DirBatch`].
///
/// Carries only metadata — no chunk information or file content.
/// The receiver uses this to determine which files have changed
/// since the last sync, avoiding unnecessary manifest building.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirBatchEntry {
    /// Relative path from sync root.
    pub path: String,
    /// File size in bytes.
    pub size: u64,
    /// Modification time (UNIX epoch seconds).
    pub mtime: u64,
    /// Unix permission bits.
    pub mode: u32,
}

impl Frame {
    /// Tag byte for this frame.
    #[must_use]
    pub fn tag(&self) -> FrameTag {
        match self {
            Self::Hello { .. } => FrameTag::Hello,
            Self::FileManifest(_) => FrameTag::FileManifest,
            Self::ChunkRequest { .. } => FrameTag::ChunkRequest,
            Self::ChunkData { .. } => FrameTag::ChunkData,
            Self::ChunkMissing { .. } => FrameTag::ChunkMissing,
            Self::Complete { .. } => FrameTag::Complete,
            Self::Error { .. } => FrameTag::Error,
            Self::Progress { .. } => FrameTag::Progress,
            Self::Cancel { .. } => FrameTag::Cancel,
            Self::KeepAlive => FrameTag::KeepAlive,
            Self::Stats { .. } => FrameTag::Stats,
            Self::Resume { .. } => FrameTag::Resume,
            Self::ManifestAck { .. } => FrameTag::ManifestAck,
            Self::DirEntry { .. } => FrameTag::DirEntry,
            Self::Symlink { .. } => FrameTag::Symlink,
            Self::HardLink { .. } => FrameTag::HardLink,
            Self::Delete { .. } => FrameTag::Delete,
            Self::EndOfTree => FrameTag::EndOfTree,
            Self::CompressedChunkData { .. } => FrameTag::CompressedChunkData,
            Self::Negotiate { .. } => FrameTag::Negotiate,
            Self::BatchFileList { .. } => FrameTag::BatchFileList,
            Self::BatchFileResponse { .. } => FrameTag::BatchFileResponse,
            Self::TinyBatch { .. } => FrameTag::TinyBatch,
            Self::DirBatch { .. } => FrameTag::DirBatch,
            Self::DirBatchResponse { .. } => FrameTag::DirBatchResponse,
            Self::SpecialFile { .. } => FrameTag::SpecialFile,
        }
    }

    /// Human-readable frame name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello { .. } => "Hello",
            Self::FileManifest(_) => "FileManifest",
            Self::ChunkRequest { .. } => "ChunkRequest",
            Self::ChunkData { .. } => "ChunkData",
            Self::ChunkMissing { .. } => "ChunkMissing",
            Self::Complete { .. } => "Complete",
            Self::Error { .. } => "Error",
            Self::Progress { .. } => "Progress",
            Self::Cancel { .. } => "Cancel",
            Self::KeepAlive => "KeepAlive",
            Self::Stats { .. } => "Stats",
            Self::Resume { .. } => "Resume",
            Self::ManifestAck { .. } => "ManifestAck",
            Self::DirEntry { .. } => "DirEntry",
            Self::Symlink { .. } => "Symlink",
            Self::HardLink { .. } => "HardLink",
            Self::Delete { .. } => "Delete",
            Self::EndOfTree => "EndOfTree",
            Self::CompressedChunkData { .. } => "CompressedChunkData",
            Self::Negotiate { .. } => "Negotiate",
            Self::BatchFileList { .. } => "BatchFileList",
            Self::BatchFileResponse { .. } => "BatchFileResponse",
            Self::TinyBatch { .. } => "TinyBatch",
            Self::DirBatch { .. } => "DirBatch",
            Self::DirBatchResponse { .. } => "DirBatchResponse",
            Self::SpecialFile { .. } => "SpecialFile",
        }
    }
}

impl fmt::Display for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame::{}", self.name())
    }
}
