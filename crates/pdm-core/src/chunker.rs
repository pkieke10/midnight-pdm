use std::io::{self, Read};
use std::path::Path;

/// Content-defined chunking parameters (bytes).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ChunkerConfig {
    pub min_bytes: usize,
    pub avg_bytes: usize,
    pub max_bytes: usize,
}

impl Default for ChunkerConfig {
    fn default() -> Self {
        Self {
            min_bytes: 256 * 1024,      // 256 KiB
            avg_bytes: 1024 * 1024,     // 1 MiB
            max_bytes: 4 * 1024 * 1024, // 4 MiB
        }
    }
}

/// One content-defined chunk: file offset + raw bytes.
#[derive(Debug)]
pub struct Chunk {
    pub offset: u64,
    pub data: Vec<u8>,
}

impl Chunk {
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

fn to_io(err: fastcdc::v2020::Error) -> io::Error {
    match err {
        fastcdc::v2020::Error::IoError(e) => e,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}

fn stream_cdc<R: Read>(reader: R, cfg: &ChunkerConfig) -> fastcdc::v2020::StreamCDC<R> {
    fastcdc::v2020::StreamCDC::new(
        reader,
        cfg.min_bytes as u32,
        cfg.avg_bytes as u32,
        cfg.max_bytes as u32,
    )
}

/// Stream-chunk any `Read` source with FastCDC. Bounded memory: at most
/// ~`max_bytes` resident per yielded chunk.
pub fn chunk_reader<R: Read>(
    reader: R,
    cfg: &ChunkerConfig,
) -> impl Iterator<Item = io::Result<Chunk>> {
    stream_cdc(reader, cfg).map(|res| {
        res.map(|c| Chunk {
            offset: c.offset,
            data: c.data,
        })
        .map_err(to_io)
    })
}

/// Chunk a file on disk.
pub fn chunk_file(path: &Path, cfg: &ChunkerConfig) -> io::Result<Vec<Chunk>> {
    let f = std::fs::File::open(path)?;
    chunk_reader(f, cfg).collect()
}

/// Chunk an in-memory buffer (tests, small files).
pub fn chunk_slice(data: &[u8], cfg: &ChunkerConfig) -> io::Result<Vec<Chunk>> {
    chunk_reader(std::io::Cursor::new(data), cfg).collect()
}

/// `(offset, len, blake3_hex)` for every chunk in a file.
pub fn chunk_hashes_file(
    path: &Path,
    cfg: &ChunkerConfig,
) -> io::Result<Vec<(u64, usize, String)>> {
    let f = std::fs::File::open(path)?;
    let mut out = Vec::new();
    for c in chunk_reader(f, cfg) {
        let c = c?;
        out.push((c.offset, c.len(), crate::hash::blake3_hex(&c.data)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_cover_input() {
        let data = vec![0xABu8; 3 * 1024 * 1024 + 123];
        let cfg = ChunkerConfig::default();
        let chunks = chunk_slice(&data, &cfg).unwrap();
        assert!(!chunks.is_empty());
        let total: usize = chunks.iter().map(|c| c.len()).sum();
        assert_eq!(total, data.len());
        let mut expect = 0u64;
        for c in &chunks {
            assert_eq!(c.offset, expect);
            expect += c.len() as u64;
        }
    }

    #[test]
    fn cdc_reuse_after_insert() {
        let mut base = Vec::with_capacity(8 << 20);
        let mut x = 0x9E3779B97F4A7C15u64;
        while base.len() < (8 << 20) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            base.extend_from_slice(&x.to_le_bytes());
        }
        let cfg = ChunkerConfig {
            min_bytes: 64 * 1024,
            avg_bytes: 256 * 1024,
            max_bytes: 1024 * 1024,
        };
        let orig = chunk_slice(&base, &cfg).unwrap();
        let orig_hashes: Vec<String> = orig
            .iter()
            .map(|c| crate::hash::blake3_hex(&c.data))
            .collect();

        let mut edited = base.clone();
        edited.splice(1000..1000, vec![0xCD; 1000]);
        let new = chunk_slice(&edited, &cfg).unwrap();
        let new_hashes: Vec<String> = new
            .iter()
            .map(|c| crate::hash::blake3_hex(&c.data))
            .collect();

        let reused = orig_hashes
            .iter()
            .filter(|h| new_hashes.contains(h))
            .count();
        assert!(
            reused * 10 >= orig_hashes.len() * 9,
            "only {reused}/{} chunks reused",
            orig_hashes.len()
        );
    }

    #[test]
    fn empty_and_tiny() {
        let cfg = ChunkerConfig::default();
        assert!(chunk_slice(&[], &cfg).unwrap().is_empty());
        let one = chunk_slice(&[1, 2, 3], &cfg).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].data, vec![1, 2, 3]);
    }
}
