//! Every request a device makes is signed with a key that was made on the device and never leaves it.
//! There is no password and no session token to steal: a copied request works once, for a few minutes, and only as it was.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::files::{hex, sha256_hex};

/// How far a device's clock may be from the server's.
pub const MAX_CLOCK_SKEW_SECONDS: i64 = 300;

pub const HEADER_DEVICE: &str = "X-Ekido-Device";
pub const HEADER_TIME: &str = "X-Ekido-Time";
pub const HEADER_NONCE: &str = "X-Ekido-Nonce";
pub const HEADER_SIGNATURE: &str = "X-Ekido-Signature";

/// What gets signed. `path` has no query string: no route a device calls takes one.
fn text(method: &str, path: &str, time: i64, nonce: &str, body_sha256: &str) -> String {
    format!("ekido-devices/v1\n{method}\n{path}\n{time}\n{nonce}\n{body_sha256}")
}

pub struct Identity(SigningKey);

/// The values for the time, nonce and signature headers.
#[derive(Debug, Clone, PartialEq)]
pub struct Signed {
    pub time: i64,
    pub nonce: String,
    pub signature: String,
}

impl Identity {
    pub fn create() -> Result<Self, getrandom::Error> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }

    /// From the 32 bytes the app keeps in the device's protected storage.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    pub fn seed(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    pub fn public_key(&self) -> String {
        B64.encode(self.0.verifying_key().as_bytes())
    }

    pub fn sign(
        &self,
        method: &str,
        path: &str,
        time: i64,
        body: &[u8],
    ) -> Result<Signed, getrandom::Error> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random)?;
        let nonce = hex(&random);
        let signature = self
            .0
            .sign(text(method, path, time, &nonce, &sha256_hex(body)).as_bytes());
        Ok(Signed {
            time,
            nonce,
            signature: B64.encode(signature.to_bytes()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    BadKey,
    BadNonce,
    WrongTime,
    BadSignature,
}

/// The key a device sends when it joins, if it can be used at all.
pub fn parse_public_key(public_key: &str) -> Result<VerifyingKey, Refused> {
    let bytes: [u8; 32] = B64
        .decode(public_key)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(Refused::BadKey)?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| Refused::BadKey)?;
    if key.is_weak() {
        return Err(Refused::BadKey);
    }
    Ok(key)
}

/// Checks the signature and the time. The caller must also refuse a nonce it has already seen from this device.
pub fn verify(
    public_key: &str,
    method: &str,
    path: &str,
    signed: &Signed,
    body: &[u8],
    now: i64,
) -> Result<(), Refused> {
    if now.abs_diff(signed.time) > MAX_CLOCK_SKEW_SECONDS as u64 {
        return Err(Refused::WrongTime);
    }
    verify_kept(public_key, method, path, signed, &sha256_hex(body))
}

/// Checks a request that was kept as evidence: only the body's hash is needed, and it may be old. Never enough to let a request in.
pub fn verify_kept(
    public_key: &str,
    method: &str,
    path: &str,
    signed: &Signed,
    body_sha256: &str,
) -> Result<(), Refused> {
    let key = parse_public_key(public_key)?;
    if signed.nonce.len() != 32 || !signed.nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Refused::BadNonce);
    }
    let bytes: [u8; 64] = B64
        .decode(&signed.signature)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(Refused::BadSignature)?;
    key.verify_strict(
        text(method, path, signed.time, &signed.nonce, body_sha256).as_bytes(),
        &Signature::from_bytes(&bytes),
    )
    .map_err(|_| Refused::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_560_000;
    const PATH: &str = "/v1/work/lease";

    fn signed() -> (Identity, Signed) {
        let me = Identity::from_seed(&[7; 32]);
        let signed = me.sign("POST", PATH, NOW, b"{}").unwrap();
        (me, signed)
    }

    #[test]
    fn a_signed_request_is_accepted() {
        let (me, s) = signed();
        assert_eq!(
            verify(&me.public_key(), "POST", PATH, &s, b"{}", NOW + 299),
            Ok(())
        );
    }

    #[test]
    fn changing_anything_breaks_it() {
        let (me, s) = signed();
        let key = me.public_key();
        let bad = Err(Refused::BadSignature);
        assert_eq!(verify(&key, "GET", PATH, &s, b"{}", NOW), bad);
        assert_eq!(verify(&key, "POST", "/v1/other", &s, b"{}", NOW), bad);
        assert_eq!(verify(&key, "POST", PATH, &s, b"{ }", NOW), bad);
        let later = Signed {
            time: s.time + 1,
            ..s.clone()
        };
        assert_eq!(verify(&key, "POST", PATH, &later, b"{}", NOW), bad);
        let other = Signed {
            nonce: "0".repeat(32),
            ..s.clone()
        };
        assert_eq!(verify(&key, "POST", PATH, &other, b"{}", NOW), bad);
        let stranger = Identity::from_seed(&[8; 32]).public_key();
        assert_eq!(verify(&stranger, "POST", PATH, &s, b"{}", NOW), bad);
    }

    #[test]
    fn old_and_future_requests_are_refused() {
        let (me, s) = signed();
        for now in [NOW + 301, NOW - 301, i64::MIN, i64::MAX] {
            assert_eq!(
                verify(&me.public_key(), "POST", PATH, &s, b"{}", now),
                Err(Refused::WrongTime)
            );
        }
    }

    #[test]
    fn nonsense_is_refused_without_a_crash() {
        let (me, s) = signed();
        assert_eq!(
            verify("not a key", "POST", PATH, &s, b"{}", NOW),
            Err(Refused::BadKey)
        );
        let weak = B64.encode([0u8; 32]);
        assert_eq!(parse_public_key(&weak), Err(Refused::BadKey));
        // One that is too short, and one of the right length with a line break in it.
        for nonce in [s.nonce[1..].to_string(), format!("{}\n", &s.nonce[1..])] {
            let changed = Signed { nonce, ..s.clone() };
            assert_eq!(
                verify(&me.public_key(), "POST", PATH, &changed, b"{}", NOW),
                Err(Refused::BadNonce)
            );
        }
        let signature = Signed {
            signature: "AA==".into(),
            ..s
        };
        assert_eq!(
            verify(&me.public_key(), "POST", PATH, &signature, b"{}", NOW),
            Err(Refused::BadSignature)
        );
    }

    #[test]
    fn a_saved_key_is_the_same_device() {
        let me = Identity::create().unwrap();
        assert_eq!(
            Identity::from_seed(&me.seed()).public_key(),
            me.public_key()
        );
        assert_ne!(Identity::create().unwrap().public_key(), me.public_key());
    }
}
