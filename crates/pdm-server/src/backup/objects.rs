use super::fs::{create_dir, directory, regular, required, temporary_name, write_bytes, Mount};
use anyhow::{ensure, Context, Result};
use pdm_core::hash::{blake3_hex, is_blake3_hex};
use pdm_core::manifest::Manifest;
use rusqlite::Connection;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) fn valid_hash(hash: &str) -> bool {
    is_blake3_hex(hash) && !hash.bytes().any(|b| b.is_ascii_uppercase())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Chunk,
    Manifest,
}

impl Kind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Manifest => "manifest",
        }
    }
}

pub(super) struct Objects {
    blobs: PathBuf,
    manifests: PathBuf,
    mount: Option<Mount>,
}

impl Objects {
    pub(super) fn new(blobs: PathBuf, manifests: PathBuf) -> Self {
        Self {
            blobs,
            manifests,
            mount: None,
        }
    }

    pub(super) fn at(base: &Path) -> Self {
        Self::new(base.join("blobs"), base.join("manifests"))
    }

    pub(super) fn managed(base: &Path) -> Result<Self> {
        let mut store = Self::at(base);
        store.mount = Some(Mount::at(base)?);
        Ok(store)
    }

    fn directory(&self, path: &Path) -> Result<bool> {
        let exists = directory(path)?;
        if exists {
            if let Some(mount) = &self.mount {
                mount.check(path)?;
            }
        }
        Ok(exists)
    }

    pub(super) fn root(&self, kind: Kind) -> &Path {
        match kind {
            Kind::Chunk => &self.blobs,
            Kind::Manifest => &self.manifests,
        }
    }

    pub(super) fn path(&self, kind: Kind, hash: &str) -> Result<PathBuf> {
        ensure!(valid_hash(hash), "invalid {} key {hash:?}", kind.label());
        let root = self.root(kind);
        self.directory(root)?;
        Ok(match kind {
            Kind::Chunk => {
                let first = root.join(&hash[..2]);
                let second = first.join(&hash[2..4]);
                self.directory(&first)?;
                self.directory(&second)?;
                second.join(hash)
            }
            Kind::Manifest => root.join(format!("{hash}.json")),
        })
    }

    pub(super) fn write_chunk(&self, hash: &str, source: &Path, info: &Chunk) -> Result<()> {
        let path = self.path(Kind::Chunk, hash)?;
        create_dir(path.parent().context("chunk path has no parent")?)?;
        super::fs::atomic(&path, |f| verify_chunk(source, hash, info, f))
    }

    pub(super) fn write_manifest(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        let path = self.path(Kind::Manifest, hash)?;
        create_dir(&self.manifests)?;
        write_bytes(&path, bytes)
    }

    pub(super) fn manifest(&self, hash: &str, refs: &References) -> Result<Vec<u8>> {
        let path = self.path(Kind::Manifest, hash)?;
        required(&path)?;
        let bytes = fs::read(path)?;
        ensure!(
            blake3_hex(&bytes) == hash,
            "manifest {hash} digest mismatch"
        );
        let m: Manifest =
            serde_json::from_slice(&bytes).with_context(|| format!("manifest {hash}"))?;
        crate::api::manifests::validate_manifest(&m)
            .map_err(|e| anyhow::anyhow!("manifest {hash}: {e}"))?;
        if let Some((size, file_hash)) = refs.manifests.get(hash) {
            ensure!(
                m.file_size == *size && m.file_hash == *file_hash,
                "manifest {hash} disagrees with file revision metadata"
            );
        }
        for chunk in &m.chunks {
            let info = refs.chunks.get(&chunk.hash).with_context(|| {
                format!(
                    "manifest {hash} references unregistered chunk {}",
                    chunk.hash
                )
            })?;
            ensure!(
                chunk.len == info.raw,
                "manifest {hash} has incorrect length for chunk {}",
                chunk.hash
            );
        }
        Ok(bytes)
    }

    pub(super) fn inventory(
        &self,
        kind: Kind,
        mut visit: impl FnMut(Option<&str>, &Path, fs::Metadata) -> Result<()>,
    ) -> Result<()> {
        let root = self.root(kind);
        if !self.directory(root)? {
            return Ok(());
        }
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            match kind {
                Kind::Manifest => {
                    if let Some(hash) = name.strip_suffix(".json").filter(|h| valid_hash(h)) {
                        visit(Some(hash), &path, required(&path)?)?;
                    } else if temporary_name(name) {
                        visit(None, &path, required(&path)?)?;
                    }
                }
                Kind::Chunk if shard(name) => {
                    if !self.directory(&path)? {
                        continue;
                    }
                    for second in fs::read_dir(&path)? {
                        let second = second?;
                        let prefix = second.file_name();
                        let Some(prefix) = prefix.to_str().filter(|p| shard(p)) else {
                            continue;
                        };
                        if !self.directory(&second.path())? {
                            continue;
                        }
                        for blob in fs::read_dir(second.path())? {
                            let blob = blob?;
                            let key = blob.file_name();
                            let Some(key) = key.to_str() else { continue };
                            let path = blob.path();
                            if valid_hash(key) && &key[..2] == name && &key[2..4] == prefix {
                                visit(Some(key), &path, required(&path)?)?;
                            } else if temporary_name(key) {
                                visit(None, &path, required(&path)?)?;
                            }
                        }
                    }
                }
                Kind::Chunk => {}
            }
        }
        Ok(())
    }
}

fn shard(s: &str) -> bool {
    s.len() == 2
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(PartialEq, Eq)]
pub(super) struct Chunk {
    pub(super) raw: u64,
    pub(super) stored: u64,
    codec: String,
}

pub(super) struct References {
    pub(super) chunks: HashMap<String, Chunk>,
    pub(super) manifests: HashMap<String, (u64, String)>,
}

impl References {
    pub(super) fn read(db: &Connection) -> Result<Self> {
        let mut chunks = HashMap::new();
        let mut stmt = db.prepare("SELECT chunk_hash, raw_size, stored_size, codec FROM chunks")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            let info = Chunk {
                raw: row.get(1)?,
                stored: row.get(2)?,
                codec: row.get(3)?,
            };
            ensure!(
                valid_hash(&hash)
                    && (1..=64 * 1024 * 1024).contains(&info.raw)
                    && (1..=64 * 1024 * 1024).contains(&info.stored)
                    && matches!(info.codec.as_str(), "none" | "zstd")
                    && (info.codec != "none" || info.raw == info.stored),
                "invalid chunk metadata for {hash:?}"
            );
            chunks.insert(hash, info);
        }
        let mut manifests = HashMap::new();
        let mut stmt =
            db.prepare("SELECT DISTINCT manifest_hash, file_size, file_hash FROM file_versions")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            let revision: (u64, String) = (row.get(1)?, row.get(2)?);
            ensure!(valid_hash(&hash), "invalid manifest key {hash:?}");
            if let Some(old) = manifests.insert(hash.clone(), revision.clone()) {
                ensure!(old == revision, "conflicting revision metadata for {hash}");
            }
        }
        // The current-file index must point into the retained revision set.
        let invalid: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM files f WHERE f.latest_manifest IS NOT NULL AND NOT EXISTS(
                SELECT 1 FROM file_versions v WHERE v.vault_id=f.vault_id AND v.rel_path=f.rel_path
                    AND v.version=f.latest_version AND v.manifest_hash=f.latest_manifest))",
            [], |row| row.get(0),
        )?;
        ensure!(!invalid, "file index points to a missing revision");
        Ok(Self { chunks, manifests })
    }

    pub(super) fn ensure_counts(&self, chunks: u64, manifests: u64) -> Result<()> {
        ensure!(
            self.chunks.len() as u64 == chunks && self.manifests.len() as u64 == manifests,
            "snapshot object counts disagree with the database"
        );
        Ok(())
    }
}

pub(super) fn check_size(path: &Path, stored: u64) -> Result<bool> {
    let Some(meta) = regular(path)? else {
        return Ok(false);
    };
    ensure!(
        meta.len() == stored,
        "unexpected size for {}",
        path.display()
    );
    Ok(true)
}

pub(super) fn verify_chunk(
    path: &Path,
    hash: &str,
    info: &Chunk,
    mut out: impl Write,
) -> Result<()> {
    ensure!(check_size(path, info.stored)?, "missing chunk {hash}");
    let mut from = File::open(path)?.take(info.stored + 1);
    // The bound also limits reads if an object changes outside repository operations.
    let mut encoded = Vec::new();
    from.read_to_end(&mut encoded)?;
    ensure!(
        encoded.len() as u64 == info.stored,
        "chunk {hash} changed during read"
    );
    let mut hasher = blake3::Hasher::new();
    let raw = if info.codec == "zstd" {
        let decoder = zstd::stream::read::Decoder::new(encoded.as_slice())
            .with_context(|| format!("decoding chunk {hash}"))?;
        io::copy(&mut decoder.take(info.raw + 1), &mut hasher)
            .with_context(|| format!("decoding chunk {hash}"))?
    } else {
        hasher.update(&encoded);
        encoded.len() as u64
    };
    ensure!(
        raw == info.raw && hasher.finalize().to_hex().as_str() == hash,
        "chunk {hash} failed integrity verification"
    );
    out.write_all(&encoded)?;
    Ok(())
}
