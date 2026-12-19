//! Content-addressed blob storage. Local filesystem backend:
//! `blobs/<aa>/<bb>/<hash>` for chunks, `manifests/<hash>.json` for manifests.
//!
//! Every storage key is a 64-char BLAKE3 hex digest validated before it
//! touches the filesystem, so caller-supplied hashes cannot traverse paths.

use anyhow::{Context, Result};
use pdm_core::hash::is_blake3_hex;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Content-addressed chunk store.
pub trait BlobStore: Send + Sync {
    /// Store `data` under its content `hash`; idempotent for existing blobs.
    fn put(&self, hash: &str, data: &[u8]) -> Result<()>;
    /// Write once, reporting whether this call installed the encoding.
    fn put_if_absent(&self, hash: &str, data: &[u8]) -> Result<bool> {
        self.put(hash, data)?;
        Ok(false)
    }
    /// Read the stored bytes for `hash` (still encoded in its stored codec).
    fn get(&self, hash: &str) -> Result<Vec<u8>>;
    /// Whether a blob for `hash` exists.
    fn exists(&self, hash: &str) -> bool;
}

/// Write `data` to `path` via a sibling temp file + rename.
/// Existing content-addressed files are treated as already written.
fn atomic_write(path: &Path, data: &[u8]) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    let parent = path
        .parent()
        .context("storage object has no parent directory")?;
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".pdm-tmp-")
        .tempfile_in(parent)?;
    temp.write_all(data)?;
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn invalid_hash(hash: &str) -> anyhow::Error {
    anyhow::anyhow!("invalid content hash: {hash:?}")
}

/// Local filesystem blob store rooted at `<data_dir>/blobs`.
#[derive(Debug, Clone)]
pub struct LocalBlobStore {
    root: PathBuf,
}

impl LocalBlobStore {
    /// Create a store rooted at `root` (directory is created lazily).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path_for(&self, hash: &str) -> PathBuf {
        let (a, rest) = hash.split_at(2.min(hash.len()));
        let (b, _) = rest.split_at(2.min(rest.len()));
        self.root.join(a).join(b).join(hash)
    }
}

impl BlobStore for LocalBlobStore {
    fn put(&self, hash: &str, data: &[u8]) -> Result<()> {
        self.put_if_absent(hash, data).map(|_| ())
    }

    fn put_if_absent(&self, hash: &str, data: &[u8]) -> Result<bool> {
        if !is_blake3_hex(hash) {
            return Err(invalid_hash(hash));
        }
        atomic_write(&self.path_for(hash), data)
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        if !is_blake3_hex(hash) {
            return Err(invalid_hash(hash));
        }
        std::fs::read(self.path_for(hash)).with_context(|| format!("blob {hash}"))
    }

    fn exists(&self, hash: &str) -> bool {
        is_blake3_hex(hash) && self.path_for(hash).exists()
    }
}

/// Manifest store: plain JSON files under `<data_dir>/manifests/<hash>.json`.
#[derive(Debug, Clone)]
pub struct ManifestStore {
    dir: PathBuf,
}

impl ManifestStore {
    /// Create a manifest store rooted at `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path_for(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("{hash}.json"))
    }

    /// Atomically store a canonical manifest JSON under its `hash`.
    pub fn put(&self, hash: &str, json: &[u8]) -> Result<()> {
        if !is_blake3_hex(hash) {
            return Err(invalid_hash(hash));
        }
        atomic_write(&self.path_for(hash), json).map(|_| ())
    }

    /// Read a stored manifest; rejects malformed hash keys as `InvalidInput`.
    pub fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        if !is_blake3_hex(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid manifest hash: {hash:?}"),
            ));
        }
        std::fs::read(self.path_for(hash))
    }

    /// Whether a manifest exists for `hash`.
    pub fn exists(&self, hash: &str) -> bool {
        is_blake3_hex(hash) && self.path_for(hash).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(label: &str) -> String {
        blake3::hash(label.as_bytes()).to_hex().to_string()
    }

    #[test]
    fn blob_roundtrip_and_dedup() {
        let tmp = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::new(tmp.path().join("blobs"));
        let hash = digest("hello");
        assert!(!store.exists(&hash));
        assert!(store.get(&hash).is_err());

        store.put(&hash, b"encoded bytes").unwrap();
        assert!(store.exists(&hash));
        assert_eq!(store.get(&hash).unwrap(), b"encoded bytes");

        // Second put is a no-op and preserves the existing content.
        store.put(&hash, b"encoded bytes").unwrap();
        assert_eq!(store.get(&hash).unwrap(), b"encoded bytes");
    }

    #[test]
    fn blob_rejects_traversal_hashes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("blobs");
        let store = LocalBlobStore::new(&root);
        for bad in ["", "../escape", "short", &"z".repeat(64)] {
            assert!(store.put(bad, b"x").is_err(), "put {bad:?}");
            assert!(store.get(bad).is_err(), "get {bad:?}");
            assert!(!store.exists(bad), "exists {bad:?}");
        }
        assert!(!tmp.path().join("escape").exists());
    }

    #[test]
    fn manifest_store_roundtrip_and_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(tmp.path().join("manifests"));
        let hash = digest("manifest");
        assert!(!store.exists(&hash));
        assert!(store.get(&hash).is_err());

        store.put(&hash, br#"{"schema_version":1}"#).unwrap();
        assert!(store.exists(&hash));
        assert_eq!(
            store.get(&hash).unwrap(),
            br#"{"schema_version":1}"#.to_vec()
        );

        assert!(store.put("../bad", b"{}").is_err());
        assert!(store.get("../bad").is_err());
        assert!(!store.exists("../bad"));
    }
}
