use serde::{Deserialize, Serialize};

/// One chunk reference inside a manifest. `len` is the uncompressed length.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkEntry {
    /// BLAKE3 hex of the uncompressed chunk contents.
    pub hash: String,
    /// Byte offset within the file.
    pub offset: u64,
    /// Uncompressed length in bytes.
    pub len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkerInfo {
    pub algorithm: String,
    pub min_bytes: usize,
    pub avg_bytes: usize,
    pub max_bytes: usize,
}

/// Immutable file version manifest (spec §6.3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub vault_id: String,
    pub rel_path: String,
    pub version: u64,
    /// BLAKE3 hex of the parent manifest, empty for version 1.
    pub parent_manifest_hash: String,
    /// BLAKE3 hex of the whole uncompressed file.
    pub file_hash: String,
    pub file_size: u64,
    pub chunker: ChunkerInfo,
    pub chunks: Vec<ChunkEntry>,
    pub author: String,
    pub device_id: String,
    pub timestamp_unix: i64,
    #[serde(default)]
    pub comment: String,
}

impl Manifest {
    pub fn canonical_json(&self) -> serde_json::Result<Vec<u8>> {
        // serde_json preserves struct field order -> deterministic bytes.
        serde_json::to_vec(self)
    }

    /// Content hash of the manifest itself (used as manifest_hash / CAS key).
    pub fn manifest_hash(&self) -> serde_json::Result<String> {
        Ok(crate::hash::blake3_hex(&self.canonical_json()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        Manifest {
            schema_version: 1,
            vault_id: "v".into(),
            rel_path: "a/b.sldprt".into(),
            version: 1,
            parent_manifest_hash: String::new(),
            file_hash: "f".repeat(64),
            file_size: 10,
            chunker: ChunkerInfo {
                algorithm: "fastcdc-v2020".into(),
                min_bytes: 1,
                avg_bytes: 2,
                max_bytes: 3,
            },
            chunks: vec![ChunkEntry {
                hash: "c".repeat(64),
                offset: 0,
                len: 10,
            }],
            author: "u".into(),
            device_id: "d".into(),
            timestamp_unix: 0,
            comment: String::new(),
        }
    }

    #[test]
    fn roundtrip_and_stable_hash() {
        let m = sample();
        let j = m.canonical_json().unwrap();
        let back: Manifest = serde_json::from_slice(&j).unwrap();
        assert_eq!(back.manifest_hash().unwrap(), m.manifest_hash().unwrap());
    }
}
