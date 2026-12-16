//! Content-addressed blob storage. Local filesystem backend:
//! `blobs/<aa>/<bb>/<hash>` for chunks, `manifests/<hash>.json` for manifests.

use anyhow::{Context, Result};
use std::io;
use std::path::PathBuf;

pub trait BlobStore: Send + Sync {
    fn put(&self, hash: &str, data: &[u8]) -> Result<()>;
    fn get(&self, hash: &str) -> Result<Vec<u8>>;
    fn exists(&self, hash: &str) -> bool;
}

#[derive(Debug, Clone)]
pub struct LocalBlobStore {
    root: PathBuf,
}

impl LocalBlobStore {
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
        let path = self.path_for(hash);
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_file_name(format!("{}.tmp{}", hash, std::process::id()));
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        std::fs::read(self.path_for(hash)).with_context(|| format!("blob {hash}"))
    }

    fn exists(&self, hash: &str) -> bool {
        self.path_for(hash).exists()
    }
}

/// Manifest store: plain JSON files under `<data_dir>/manifests/<hash>.json`.
#[derive(Debug, Clone)]
pub struct ManifestStore {
    dir: PathBuf,
}

impl ManifestStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path_for(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("{hash}.json"))
    }

    pub fn put(&self, hash: &str, json: &[u8]) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path_for(hash);
        let tmp = self.dir.join(format!("{hash}.tmp{}", std::process::id()));
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.path_for(hash))
    }

    pub fn exists(&self, hash: &str) -> bool {
        self.path_for(hash).exists()
    }
}
