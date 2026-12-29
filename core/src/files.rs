//! A model file is used only when its size and SHA-256 are the ones the server named.

use std::io::{self, Read};

use sha2::{Digest, Sha256};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Reads to the end in small pieces, so a model of any size fits in a phone's memory. Stops as soon as it is too long.
pub fn matches(mut file: impl Read, sha256: &str, bytes: u64) -> io::Result<bool> {
    let (mut hash, mut seen, mut buffer) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    loop {
        let n = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        seen += n as u64;
        if seen > bytes {
            return Ok(false);
        }
        hash.update(&buffer[..n]);
    }
    Ok(seen == bytes && hex(&hash.finalize()) == sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_must_match_in_size_and_hash() {
        let sha = sha256_hex(b"model");
        assert!(matches(&b"model"[..], &sha, 5).unwrap());
        assert!(!matches(&b"model"[..], &sha, 6).unwrap(), "too short");
        assert!(!matches(&b"model!"[..], &sha, 5).unwrap(), "too long");
        assert!(!matches(&b"m0del"[..], &sha, 5).unwrap(), "changed");
    }

    #[test]
    fn the_hash_is_the_usual_sha256() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
