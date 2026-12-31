//! What this app keeps in the login Keychain.

/// What `bulk.rs` asks its app for: a way to protect the device key. On Windows that is DPAPI; here the key goes into the Keychain and the file
/// on disk only holds the name it is kept under.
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

/// Finished answers that the server doesn't have yet, so that a restart doesn't throw them away. They are a customer's, so they are in the
/// Keychain and not in a file. There is one piece at most, because the app answers one at a time.
pub mod unsent {
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use crate::bulk::PendingResult;

    const SERVICE: &str = "xyz.ekido.mac.unsent-answers";

    /// When the Keychain refuses, the answers are still in memory, and only a restart loses them.
    pub fn keep(done: &PendingResult) {
        if let Ok(bytes) = serde_json::to_vec(done) {
            let _ = set_generic_password(SERVICE, &done.device_id, &bytes);
        }
    }

    /// What is too late to be sent is removed.
    pub fn read(device_id: &str) -> Option<PendingResult> {
        let bytes = get_generic_password(SERVICE, device_id).ok()?;
        let done = serde_json::from_slice(&bytes).ok();
        let done = done.filter(|done: &PendingResult| !done.is_expired());
        if done.is_none() {
            forget(device_id);
        }
        done
    }

    pub fn forget(device_id: &str) {
        let _ = delete_generic_password(SERVICE, device_id);
    }
}
