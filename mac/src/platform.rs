//! What `bulk.rs` asks its app for: a way to protect the device key. On Windows that is DPAPI; here the key goes into the login Keychain and
//! the file on disk only holds the name it is kept under.

pub mod dpapi {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::time::{SystemTime, UNIX_EPOCH};

    const SERVICE: &str = "xyz.ekido.mac.device-key";

    pub fn seal(secret: &[u8]) -> Option<Vec<u8>> {
        let name = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos()
        );
        set_generic_password(SERVICE, &name, secret).ok()?;
        Some(name.into_bytes())
    }

    pub fn open(sealed: &[u8]) -> Option<Vec<u8>> {
        get_generic_password(SERVICE, std::str::from_utf8(sealed).ok()?).ok()
    }

    /// Tests put keys into the real Keychain, and take them out again.
    #[cfg(test)]
    pub fn forget(sealed: &[u8]) {
        let name = std::str::from_utf8(sealed).unwrap();
        security_framework::passwords::delete_generic_password(SERVICE, name).unwrap();
    }
}
