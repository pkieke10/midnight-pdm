use pdm_core::cas::{assemble_and_verify, LocalCas};
use pdm_core::chunker::{chunk_file, ChunkerConfig};
use pdm_core::compress::compress;
use pdm_core::hash::blake3_hex;
use pdm_core::manifest::{ChunkEntry, ChunkerInfo, Manifest};

fn make_test_file(dir: &std::path::Path, size: usize) -> std::path::PathBuf {
    // Deterministic pseudo-random content so CDC sees real boundaries.
    let mut data = Vec::with_capacity(size);
    let mut x = 0x123456789ABCDEFu64;
    while data.len() < size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        data.extend_from_slice(&x.to_le_bytes());
    }
    data.truncate(size);
    let p = dir.join("big.bin");
    std::fs::write(&p, &data).unwrap();
    p
}

#[test]
fn chunk_compress_store_assemble_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_test_file(dir.path(), 5 * 1024 * 1024 + 77);
    let cfg = ChunkerConfig {
        min_bytes: 64 * 1024,
        avg_bytes: 256 * 1024,
        max_bytes: 1024 * 1024,
    };

    let chunks = chunk_file(&path, &cfg).unwrap();
    assert!(chunks.len() > 3);

    let cas = LocalCas::new(dir.path().join("cas"));
    let mut entries = Vec::new();
    for c in &chunks {
        let hash = blake3_hex(&c.data);
        let (stored, zstd) = compress(&c.data, 3).unwrap();
        // simulate server storage: codec recorded per chunk via naming; here
        // we store compressed bytes and remember codec in a side map.
        let _ = zstd;
        cas.put_blob(&hash, &stored).unwrap();
        entries.push(ChunkEntry {
            hash,
            offset: c.offset,
            len: c.len() as u64,
        });
    }

    let file_bytes = std::fs::read(&path).unwrap();
    let manifest = Manifest {
        schema_version: 1,
        vault_id: "test".into(),
        rel_path: "big.bin".into(),
        version: 1,
        parent_manifest_hash: String::new(),
        file_hash: blake3_hex(&file_bytes),
        file_size: file_bytes.len() as u64,
        chunker: ChunkerInfo {
            algorithm: "fastcdc-v2020".into(),
            min_bytes: cfg.min_bytes,
            avg_bytes: cfg.avg_bytes,
            max_bytes: cfg.max_bytes,
        },
        chunks: entries,
        author: "test".into(),
        device_id: "dev".into(),
        timestamp_unix: 0,
        comment: String::new(),
    };
    let mhash = manifest.manifest_hash().unwrap();
    cas.put_manifest(&mhash, &manifest.canonical_json().unwrap())
        .unwrap();

    // Assemble via CAS with per-chunk codec detection + hash verification.
    let assembled = assemble_and_verify(&cas, &manifest).unwrap();
    assert_eq!(assembled, file_bytes);
    let _ = mhash;
}

#[test]
fn dedup_across_files() {
    let dir = tempfile::tempdir().unwrap();
    let p1 = make_test_file(dir.path(), 2 * 1024 * 1024);
    let p2 = dir.path().join("copy.bin");
    std::fs::copy(&p1, &p2).unwrap();
    let cfg = ChunkerConfig::default();
    let h1 = pdm_core::chunker::chunk_hashes_file(&p1, &cfg).unwrap();
    let h2 = pdm_core::chunker::chunk_hashes_file(&p2, &cfg).unwrap();
    assert_eq!(
        h1.iter().map(|x| &x.2).collect::<Vec<_>>(),
        h2.iter().map(|x| &x.2).collect::<Vec<_>>()
    );
}
