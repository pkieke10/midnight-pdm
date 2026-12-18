use std::io::Read;
use std::path::Path;

/// True when `s` is a lowercase 64-character BLAKE3 hex digest.
///
/// Used at trust boundaries (REST path params, manifest fields, CAS keys)
/// before a value is used as a filesystem path or header value.
pub fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn blake3_hex(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

/// Streaming BLAKE3 hash of a file -> lowercase hex.
pub fn file_hash(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_hash() {
        // blake3("") = af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262
        assert_eq!(
            blake3_hex(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn blake3_hex_validation() {
        let valid = "a".repeat(64);
        assert!(is_blake3_hex(&valid));
        assert!(is_blake3_hex(&blake3_hex(b"payload")));
        assert!(!is_blake3_hex(""));
        assert!(!is_blake3_hex(&"a".repeat(63)));
        assert!(!is_blake3_hex(&"g".repeat(64)));
        assert!(!is_blake3_hex("../../etc/passwd"));
    }
}
