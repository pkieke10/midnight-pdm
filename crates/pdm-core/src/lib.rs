//! Midnight PDM core library: vault paths, ignore rules, content-defined
//! chunking, hashing, compression, manifests, and the local CAS store.

pub mod cas;
pub mod chunker;
pub mod compress;
pub mod hash;
pub mod ignore;
pub mod manifest;
pub mod path;

pub use chunker::{chunk_reader, chunk_slice, ChunkerConfig};
pub use compress::{compress, decompress};
pub use hash::{blake3_hex, file_hash};
pub use ignore::{default_ignore_patterns, IgnoreMatcher};
pub use manifest::{ChunkEntry, ChunkerInfo, Manifest};
pub use path::RelPath;
