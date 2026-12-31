//! Download, OpenSSH Ed25519 signature verification, and safe extraction for the provider kit.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256, Sha512};
use zip::ZipArchive;

use crate::config::{
    DEFAULT_KIT_SIG_URL, DEFAULT_KIT_ZIP_URL, MAX_EXTRACTED_BYTES, MAX_EXTRACTED_FILES,
    MAX_KIT_SIG_BYTES, MAX_KIT_ZIP_BYTES, PINNED_SIGNER_KEY_B64, PINNED_SIGNER_NAMESPACE,
};
use crate::paths::AppPaths;

const SIG_BEGIN: &str = "-----BEGIN SSH SIGNATURE-----";
const SIG_END: &str = "-----END SSH SIGNATURE-----";
const SSHSIG_MAGIC: &[u8; 6] = b"SSHSIG";
const SSHSIG_VERSION: u32 = 1;

/// Downloads the signed kit zip + signature, verifies against the built-in pinned Ed25519 key,
/// and deletes both files immediately if anything fails.
pub fn download_and_verify<F>(paths: &AppPaths, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(u8, &str),
{
    paths.ensure_dirs()?;
    let zip_path = paths.downloads_dir.join("ekido-provider-kit.zip");
    let sig_path = paths.downloads_dir.join("ekido-provider-kit.zip.sig");

    // Clean any leftover download files from a previous failed attempt.
    remove_quietly(&zip_path);
    remove_quietly(&sig_path);

    on_progress(5, "Downloading provider kit…");
    download_https(DEFAULT_KIT_ZIP_URL, &zip_path, MAX_KIT_ZIP_BYTES)?;

    on_progress(20, "Downloading kit signature…");
    if let Err(err) = download_https(DEFAULT_KIT_SIG_URL, &sig_path, MAX_KIT_SIG_BYTES) {
        remove_quietly(&zip_path);
        remove_quietly(&sig_path);
        return Err(err);
    }

    on_progress(28, "Checking signature with built-in key…");
    let verify_result = (|| -> Result<(), String> {
        let zip_bytes =
            fs::read(&zip_path).map_err(|e| format!("Could not read downloaded kit: {e}"))?;
        let sig_text = fs::read_to_string(&sig_path)
            .map_err(|e| format!("Could not read downloaded signature: {e}"))?;
        let pinned_key = parse_pinned_key(PINNED_SIGNER_KEY_B64)?;
        verify_openssh_ed25519_sig(&zip_bytes, &sig_text, &pinned_key, PINNED_SIGNER_NAMESPACE)
    })();

    if let Err(err) = verify_result {
        // Hard requirement: a kit that fails signature verification is deleted and never run.
        remove_quietly(&zip_path);
        remove_quietly(&sig_path);
        return Err(format!(
            "Signature check failed — downloaded files were deleted. ({err})"
        ));
    }

    Ok(zip_path)
}

/// Safely extracts the verified zip into `paths.kit_root` with anti-Zip-Slip checks.
pub fn extract_verified_kit(zip_path: &Path, paths: &AppPaths) -> Result<(), String> {
    let staging = paths.data_dir.join("kit-staging");
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|e| format!("Could not clear staging folder: {e}"))?;
    }
    fs::create_dir_all(&staging).map_err(|e| format!("Could not create staging folder: {e}"))?;

    let result = (|| -> Result<(), String> {
        let file =
            File::open(zip_path).map_err(|e| format!("Could not open verified kit zip: {e}"))?;
        let mut archive =
            ZipArchive::new(file).map_err(|e| format!("Could not read kit archive: {e}"))?;

        if archive.len() > MAX_EXTRACTED_FILES {
            return Err("Kit archive has too many files.".to_string());
        }

        let mut total_bytes: u64 = 0;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("Could not read archive entry: {e}"))?;

            // Reject symlinks outright.
            if let Some(mode) = entry.unix_mode()
                && (mode & 0o170000) == 0o120000
            {
                return Err("Kit archive contains a symlink, which is refused.".to_string());
            }

            let name = entry
                .name()
                .map_err(|e| format!("Could not read archive entry name: {e}"))?;
            let rel = safe_zip_path(&name)?;
            let out_path = staging.join(rel);

            if entry.is_dir() {
                fs::create_dir_all(&out_path)
                    .map_err(|e| format!("Could not create kit folder: {e}"))?;
                continue;
            }

            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Could not create parent folder: {e}"))?;
            }

            let mut out =
                File::create(&out_path).map_err(|e| format!("Could not write kit file: {e}"))?;
            let mut limited =
                (&mut entry).take(MAX_EXTRACTED_BYTES.saturating_sub(total_bytes) + 1);
            let written = io::copy(&mut limited, &mut out)
                .map_err(|e| format!("Could not extract kit file: {e}"))?;
            total_bytes = total_bytes.saturating_add(written);
            if total_bytes > MAX_EXTRACTED_BYTES {
                return Err("Kit archive expands beyond the allowed size.".to_string());
            }
        }

        let staged_kit = staging.join("ekido-provider");
        if !staged_kit.join("setup.ps1").is_file() || !staged_kit.join("join.ps1").is_file() {
            return Err("Verified kit is missing setup.ps1 or join.ps1.".to_string());
        }

        let target = paths.kit_dir();
        if target.exists() {
            fs::remove_dir_all(&target)
                .map_err(|e| format!("Could not replace previous kit folder: {e}"))?;
        }
        fs::create_dir_all(&paths.kit_root)
            .map_err(|e| format!("Could not prepare kit folder: {e}"))?;
        fs::rename(&staged_kit, &target)
            .map_err(|e| format!("Could not move verified kit into place: {e}"))?;
        Ok(())
    })();

    let _ = fs::remove_dir_all(&staging);
    // Clean up download zip/sig after extraction so nothing stale sits around.
    remove_quietly(zip_path);
    remove_quietly(&paths.downloads_dir.join("ekido-provider-kit.zip.sig"));
    result
}

/// Pure-Rust OpenSSH `SSHSIG` v1 verifier for `ssh-ed25519` keys.
/// Strictly verifies: magic, version, exact pinned public key, namespace, reserved, hash alg, signature.
pub fn verify_openssh_ed25519_sig(
    message: &[u8],
    armored_sig: &str,
    expected_key: &VerifyingKey,
    expected_namespace: &str,
) -> Result<(), String> {
    let raw = decode_armored_sshsig(armored_sig)?;
    let mut cur = Reader::new(&raw);

    let magic = cur.read_bytes(6)?;
    if magic != SSHSIG_MAGIC {
        return Err("Invalid signature header.".to_string());
    }
    let version = cur.read_u32()?;
    if version != SSHSIG_VERSION {
        return Err(format!("Unsupported signature version {version}."));
    }

    let pubkey_blob = cur.read_string()?;
    let namespace = cur.read_string()?;
    let reserved = cur.read_string()?;
    let hash_alg = cur.read_string()?;
    let sig_blob = cur.read_string()?;
    if !cur.is_empty() {
        return Err("Unexpected trailing bytes in signature.".to_string());
    }

    if namespace != expected_namespace.as_bytes() {
        return Err("Signature namespace does not match ekido-provider-kit.".to_string());
    }
    if !reserved.is_empty() {
        return Err("Unexpected reserved field in signature.".to_string());
    }

    let sig_key = parse_ed25519_key_blob(pubkey_blob)?;
    if sig_key.to_bytes() != expected_key.to_bytes() {
        return Err("Signature was not made by the built-in Ekido key.".to_string());
    }

    let mut sig_cur = Reader::new(sig_blob);
    let sig_type = sig_cur.read_string()?;
    let sig_raw = sig_cur.read_string()?;
    if !sig_cur.is_empty() || sig_type != b"ssh-ed25519" {
        return Err("Signature is not a valid ssh-ed25519 signature.".to_string());
    }
    let sig_arr: [u8; 64] = sig_raw
        .try_into()
        .map_err(|_| "Ed25519 signature must be 64 bytes.".to_string())?;
    let signature = Signature::from_bytes(&sig_arr);

    let digest: Vec<u8> = match hash_alg {
        b"sha512" => Sha512::digest(message).to_vec(),
        b"sha256" => Sha256::digest(message).to_vec(),
        _ => return Err("Unsupported signature hash algorithm.".to_string()),
    };

    // Per OpenSSH PROTOCOL.sshsig: H(message) is signed inside the prefixed structure.
    let mut signed = Vec::with_capacity(128 + digest.len());
    signed.extend_from_slice(SSHSIG_MAGIC);
    write_ssh_string(&mut signed, namespace);
    write_ssh_string(&mut signed, reserved);
    write_ssh_string(&mut signed, hash_alg);
    write_ssh_string(&mut signed, &digest);

    expected_key
        .verify(&signed, &signature)
        .map_err(|_| "Ed25519 signature verification failed.".to_string())
}

pub fn parse_pinned_key(key_b64: &str) -> Result<VerifyingKey, String> {
    let blob = BASE64
        .decode(key_b64.trim())
        .map_err(|_| "Built-in public key is invalid base64.".to_string())?;
    parse_ed25519_key_blob(&blob)
}

fn parse_ed25519_key_blob(blob: &[u8]) -> Result<VerifyingKey, String> {
    let mut cur = Reader::new(blob);
    let key_type = cur.read_string()?;
    let key_bytes = cur.read_string()?;
    if !cur.is_empty() || key_type != b"ssh-ed25519" {
        return Err("Public key is not ssh-ed25519.".to_string());
    }
    let arr: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| "Ed25519 public key must be 32 bytes.".to_string())?;
    VerifyingKey::from_bytes(&arr).map_err(|_| "Invalid Ed25519 public key.".to_string())
}

fn decode_armored_sshsig(armored: &str) -> Result<Vec<u8>, String> {
    let mut inside = false;
    let mut b64 = String::new();
    for raw_line in armored.lines() {
        let line = raw_line.trim();
        if line == SIG_BEGIN {
            if inside {
                return Err("Duplicate SSH signature header.".to_string());
            }
            inside = true;
            continue;
        }
        if line == SIG_END {
            if !inside {
                return Err("Signature end marker before start.".to_string());
            }
            return BASE64
                .decode(b64.as_bytes())
                .map_err(|_| "Signature body is not valid base64.".to_string());
        }
        if inside {
            b64.push_str(line);
        }
    }
    Err("File is not an armored OpenSSH signature.".to_string())
}

fn write_ssh_string(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = bytes.len() as u32;
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(bytes);
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos == self.data.len()
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "Signature length overflow.".to_string())?;
        if end > self.data.len() {
            return Err("Signature is truncated.".to_string());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_string(&mut self) -> Result<&'a [u8], String> {
        let len = self.read_u32()? as usize;
        self.read_bytes(len)
    }
}

fn safe_zip_path(name: &str) -> Result<PathBuf, String> {
    if name.contains('\0') || name.contains('\\') {
        return Err("Unsafe path inside kit archive.".to_string());
    }
    let path = Path::new(name);
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Archive path attempts to escape install folder.".to_string());
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("Empty path inside kit archive.".to_string());
    }
    Ok(clean)
}

fn download_https(url: &str, dest: &Path, max_bytes: u64) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Only HTTPS downloads are allowed for the provider kit.".to_string());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(90))
        .redirects(3)
        .build();
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    // Reject redirects that downgrade to http://.
    if !resp.get_url().starts_with("https://") {
        return Err("Download redirected away from HTTPS; refused.".to_string());
    }

    let mut out = File::create(dest).map_err(|e| format!("Could not save download: {e}"))?;
    let mut reader = resp.into_reader().take(max_bytes + 1);
    let written =
        io::copy(&mut reader, &mut out).map_err(|e| format!("Download interrupted: {e}"))?;
    if written > max_bytes {
        remove_quietly(dest);
        return Err("Downloaded file exceeded the allowed size.".to_string());
    }
    Ok(())
}

pub fn remove_quietly(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn build_ssh_pubkey_blob(key: &VerifyingKey) -> Vec<u8> {
        let mut blob = Vec::new();
        write_ssh_string(&mut blob, b"ssh-ed25519");
        write_ssh_string(&mut blob, key.as_bytes());
        blob
    }

    fn build_armored_sig(
        message: &[u8],
        signing_key: &SigningKey,
        namespace: &str,
        hash_alg: &str,
    ) -> String {
        let digest = match hash_alg {
            "sha512" => Sha512::digest(message).to_vec(),
            "sha256" => Sha256::digest(message).to_vec(),
            _ => panic!("bad alg"),
        };
        let mut signed = Vec::new();
        signed.extend_from_slice(SSHSIG_MAGIC);
        write_ssh_string(&mut signed, namespace.as_bytes());
        write_ssh_string(&mut signed, b"");
        write_ssh_string(&mut signed, hash_alg.as_bytes());
        write_ssh_string(&mut signed, &digest);
        let sig = signing_key.sign(&signed);

        let mut sig_blob = Vec::new();
        write_ssh_string(&mut sig_blob, b"ssh-ed25519");
        write_ssh_string(&mut sig_blob, &sig.to_bytes());

        let pub_blob = build_ssh_pubkey_blob(&signing_key.verifying_key());

        let mut raw = Vec::new();
        raw.extend_from_slice(SSHSIG_MAGIC);
        raw.extend_from_slice(&SSHSIG_VERSION.to_be_bytes());
        write_ssh_string(&mut raw, &pub_blob);
        write_ssh_string(&mut raw, namespace.as_bytes());
        write_ssh_string(&mut raw, b"");
        write_ssh_string(&mut raw, hash_alg.as_bytes());
        write_ssh_string(&mut raw, &sig_blob);

        format!("{SIG_BEGIN}\n{}\n{SIG_END}\n", BASE64.encode(&raw))
    }

    #[test]
    fn pinned_key_parses_cleanly() {
        let key = parse_pinned_key(PINNED_SIGNER_KEY_B64).expect("valid pinned key");
        assert_eq!(key.as_bytes().len(), 32);
    }

    #[test]
    fn verifies_valid_and_rejects_tampered_namespace_and_key() {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let other = SigningKey::from_bytes(&[9u8; 32]);
        let msg = b"ekido-provider-kit-payload";
        let sig = build_armored_sig(msg, &signing, PINNED_SIGNER_NAMESPACE, "sha512");

        assert!(
            verify_openssh_ed25519_sig(
                msg,
                &sig,
                &signing.verifying_key(),
                PINNED_SIGNER_NAMESPACE
            )
            .is_ok()
        );

        // Tampered payload
        assert!(
            verify_openssh_ed25519_sig(
                b"tampered-payload",
                &sig,
                &signing.verifying_key(),
                PINNED_SIGNER_NAMESPACE
            )
            .is_err()
        );

        // Wrong namespace
        assert!(
            verify_openssh_ed25519_sig(msg, &sig, &signing.verifying_key(), "other-namespace")
                .is_err()
        );

        // Wrong key
        assert!(
            verify_openssh_ed25519_sig(msg, &sig, &other.verifying_key(), PINNED_SIGNER_NAMESPACE)
                .is_err()
        );
    }

    #[test]
    fn rejects_zip_slip_paths() {
        assert!(safe_zip_path("ekido-provider/setup.ps1").is_ok());
        assert!(safe_zip_path("../evil.ps1").is_err());
        assert!(safe_zip_path("ekido-provider/../../evil.ps1").is_err());
        assert!(safe_zip_path("/etc/passwd").is_err());
        assert!(safe_zip_path("ekido-provider\\setup.ps1").is_err());
    }

    #[test]
    fn verifies_real_signed_kit_when_provided() {
        let Ok(dir) = std::env::var("EKIDO_REAL_KIT_DIR") else {
            return;
        };
        let dir = Path::new(&dir);
        let zip_bytes = fs::read(dir.join("ekido-provider-kit.zip")).expect("read real zip");
        let sig_text =
            fs::read_to_string(dir.join("ekido-provider-kit.zip.sig")).expect("read real sig");
        let pinned = parse_pinned_key(PINNED_SIGNER_KEY_B64).expect("pinned key");
        verify_openssh_ed25519_sig(&zip_bytes, &sig_text, &pinned, PINNED_SIGNER_NAMESPACE)
            .expect("real ekido-provider-kit.zip signature must verify cleanly");
        let mut flipped = zip_bytes.clone();
        flipped[0] ^= 0x01;
        assert!(
            verify_openssh_ed25519_sig(&flipped, &sig_text, &pinned, PINNED_SIGNER_NAMESPACE)
                .is_err()
        );
    }
}
