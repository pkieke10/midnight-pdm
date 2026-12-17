use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Local content-addressed store: blobs + manifests, atomic writes.
/// Layout mirrors the server blob store so code paths stay symmetric.
#[derive(Debug, Clone)]
pub struct LocalCas {
    root: PathBuf,
}

impl LocalCas {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn blob_path(&self, hash: &str) -> PathBuf {
        // shards: first 2 / next 2 hex chars
        let (a, rest) = hash.split_at(2.min(hash.len()));
        let (b, _) = rest.split_at(2.min(rest.len()));
        self.root
            .join("blobs")
            .join(a)
            .join(b)
            .join(format!("{hash}.zst"))
    }

    fn manifest_path(&self, hash: &str) -> PathBuf {
        self.root.join("manifests").join(format!("{hash}.json"))
    }

    /// Store (possibly compressed) chunk bytes under their content hash.
    /// Idempotent: existing identical entries are left alone.
    pub fn put_blob(&self, hash: &str, data: &[u8]) -> io::Result<PathBuf> {
        let path = self.blob_path(hash);
        if path.exists() {
            return Ok(path);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&path, data)
    }

    pub fn get_blob(&self, hash: &str) -> io::Result<Vec<u8>> {
        fs::read(self.blob_path(hash))
    }

    pub fn has_blob(&self, hash: &str) -> bool {
        self.blob_path(hash).exists()
    }

    pub fn put_manifest(&self, hash: &str, json: &[u8]) -> io::Result<PathBuf> {
        let path = self.manifest_path(hash);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&path, json)
    }

    pub fn get_manifest(&self, hash: &str) -> io::Result<Vec<u8>> {
        fs::read(self.manifest_path(hash))
    }

    pub fn has_manifest(&self, hash: &str) -> bool {
        self.manifest_path(hash).exists()
    }
}

/// Write via temp file + rename so readers never see partial content.
pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(path.to_path_buf())
}

/// Write assembled file bytes atomically at `dest`.
pub fn atomic_write_file(dest: &Path, data: &[u8]) -> io::Result<()> {
    atomic_write(dest, data).map(|_| ())
}

/// Assemble a file from stored chunk payloads. Codec is detected per chunk
/// (zstd frame vs raw passthrough) and every chunk is verified against its
/// BLAKE3 hash, so mis-detection cannot produce corrupt output.
pub fn assemble_and_verify(
    cas: &LocalCas,
    manifest: &crate::manifest::Manifest,
) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(manifest.file_size as usize);
    for entry in &manifest.chunks {
        let stored = cas.get_blob(&entry.hash)?;
        let raw = match crate::compress::decompress(&stored, true) {
            Ok(d) if d.len() as u64 == entry.len => d,
            _ => stored,
        };
        if raw.len() as u64 != entry.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("chunk {} length mismatch", entry.hash),
            ));
        }
        if crate::hash::blake3_hex(&raw) != entry.hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("chunk {} hash mismatch", entry.hash),
            ));
        }
        out.extend_from_slice(&raw);
    }
    if out.len() as u64 != manifest.file_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "assembled size mismatch",
        ));
    }
    if crate::hash::blake3_hex(&out) != manifest.file_hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file hash mismatch",
        ));
    }
    Ok(out)
}

/// Streaming variant of [`assemble_and_verify`]: writes the assembled file
/// to `dest` without holding it in memory. Same per-chunk and whole-file
/// verification. Caller is responsible for atomic placement of `dest`.
pub fn assemble_to_file(
    cas: &LocalCas,
    manifest: &crate::manifest::Manifest,
    dest: &Path,
) -> io::Result<()> {
    use std::io::Write;
    let mut out = io::BufWriter::new(std::fs::File::create(dest)?);
    let mut hasher = blake3::Hasher::new();
    let mut total = 0u64;
    for entry in &manifest.chunks {
        let stored = cas.get_blob(&entry.hash)?;
        let raw = match crate::compress::decompress(&stored, true) {
            Ok(d) if d.len() as u64 == entry.len => d,
            _ => stored,
        };
        if raw.len() as u64 != entry.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("chunk {} length mismatch", entry.hash),
            ));
        }
        if crate::hash::blake3_hex(&raw) != entry.hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("chunk {} hash mismatch", entry.hash),
            ));
        }
        hasher.update(&raw);
        total += raw.len() as u64;
        out.write_all(&raw)?;
    }
    out.flush()?;
    if total != manifest.file_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "assembled size mismatch",
        ));
    }
    if hasher.finalize().to_hex().as_str() != manifest.file_hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file hash mismatch",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::new(dir.path());
        let data = b"chunk-data".repeat(100);
        let hash = crate::hash::blake3_hex(&data);
        cas.put_blob(&hash, &data).unwrap();
        assert!(cas.has_blob(&hash));
        assert_eq!(cas.get_blob(&hash).unwrap(), data);
        // idempotent
        cas.put_blob(&hash, &data).unwrap();
    }

    #[test]
    fn manifest_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::new(dir.path());
        cas.put_manifest("abc", b"{}").unwrap();
        assert_eq!(cas.get_manifest("abc").unwrap(), b"{}");
    }
}
