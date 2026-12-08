//! Wire protocol: frame types, binary codec, and manifest exchange.
//!
//! The protocol uses length-prefixed frames over a reliable transport
//! (TCP/TLS/QUIC). Each frame is: `[length:u32][tag:u8][payload]`.
//!
//! # Frame types
//!
//! | Tag | Frame          | Direction   | Description |
//! |-----|----------------|-------------|-------------|
//! | 0x01| Hello          | ↔           | Version + capabilities |
//! | 0x02| FileManifest   | →           | File info + chunk index |
//! | 0x03| ChunkRequest   | ←           | Request missing chunks |
//! | 0x04| ChunkData      | →           | Chunk content |
//! | 0x05| ChunkMissing   | ←           | Report chunk not matched |
//! | 0x06| Complete       | →           | Transfer complete |
//! | 0x07| Error          | ↔           | Error condition |
//! | 0x08| Progress       | ↔           | Progress update |
//! | 0x09| Cancel         | ↔           | Cancel transfer |
//! | 0x0A| KeepAlive      | ↔           | Connection keepalive |
//! | 0x0B| Stats          | →           | Transfer statistics |
//! | 0x0C| Resume         | ↔           | Resume from checkpoint |
//! | 0x0D| ManifestAck    | ←           | Manifest received OK |
//! | 0x0E| DirEntry       | →           | Directory entry |
//! | 0x0F| Symlink        | →           | Symlink entry |
//! | 0x10| Delete         | →           | Delete instruction |
//! | 0x11| EndOfTree      | →           | End of directory tree |

pub mod codec;
pub mod frame;
pub mod manifest;
pub mod security;
