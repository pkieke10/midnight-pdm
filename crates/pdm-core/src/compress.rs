/// Compress data with zstd. If compression does not shrink the payload,
/// returns the raw bytes with `compressed=false` so callers can store them
/// with codec 'none' (incompressible CAD binaries, already-compressed archives).
pub fn compress(data: &[u8], level: i32) -> std::io::Result<(Vec<u8>, bool)> {
    let out = zstd::stream::encode_all(data, level)?;
    if out.len() < data.len() {
        Ok((out, true))
    } else {
        Ok((data.to_vec(), false))
    }
}

/// Decompress zstd data. If `was_compressed` is false the data is stored raw.
pub fn decompress(data: &[u8], was_compressed: bool) -> std::io::Result<Vec<u8>> {
    if !was_compressed {
        return Ok(data.to_vec());
    }
    zstd::stream::decode_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let data = b"hello hello hello hello".repeat(1000);
        let (c, flag) = compress(&data, 3).unwrap();
        assert!(flag);
        let d = decompress(&c, flag).unwrap();
        assert_eq!(d, data);
    }

    #[test]
    fn incompressible_passthrough() {
        // xorshift64* bytes — effectively incompressible.
        let mut data = Vec::with_capacity(100_000);
        let mut x = 0x9E3779B97F4A7C15u64;
        while data.len() < 100_000 {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            data.extend_from_slice(&x.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes());
        }
        let (c, flag) = compress(&data, 3).unwrap();
        assert!(!flag);
        assert_eq!(c, data);
    }
}
