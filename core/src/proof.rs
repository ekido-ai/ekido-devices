//! What stays provable about a bulk run: what was asked, which signed answers came back, and which of them counted.
//! Two hashes go to the Coordinator, which puts them on the chain with the other jobs' proofs. No row, answer or device is in them.
//!
//! Both are the SHA-256 of a plain text, so they can be checked later in any language.

use serde::{Deserialize, Serialize};

use crate::{
    files::sha256_hex,
    signing::{verify_kept, Refused, Signed},
};

/// The terms, fixed before any phone starts. The prompts are in the run's order.
pub fn terms_hash<'a>(
    run_id: &str,
    model_sha256: &str,
    max_tokens: u32,
    milli_paise_per_row: u64,
    prompts: impl IntoIterator<Item = &'a str>,
) -> String {
    let mut text = format!(
        "ekido-bulk-terms/v1\n{run_id}\n{model_sha256}\n{max_tokens}\n{milli_paise_per_row}"
    );
    for prompt in prompts {
        text.push('\n');
        text.push_str(&sha256_hex(prompt.as_bytes()));
    }
    sha256_hex(text.as_bytes())
}

/// One copy of a piece, as its phone signed it, and what became of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub device_id: String,
    pub public_key: String,
    pub piece_id: String,
    pub time: i64,
    pub nonce: String,
    pub signature: String,
    pub body_sha256: String,
    pub accepted: bool,
    pub milli_paise: u64,
}

impl Receipt {
    /// Whether this phone really signed this result. Needs nothing from our database.
    pub fn check(&self) -> Result<(), Refused> {
        let signed = Signed {
            time: self.time,
            nonce: self.nonce.clone(),
            signature: self.signature.clone(),
        };
        let path = format!("/v1/work/{}/result", self.piece_id);
        verify_kept(&self.public_key, "POST", &path, &signed, &self.body_sha256)
    }
}

/// Every copy that was compared, and the answers the customer got. The receipts are in the order they are listed.
pub fn verdict_hash<'a>(
    run_id: &str,
    receipts: &[Receipt],
    answers: impl IntoIterator<Item = &'a str>,
) -> String {
    let mut text = format!("ekido-bulk-verdict/v1\n{run_id}\n{}", receipts.len());
    for r in receipts {
        text.push_str(&format!(
            "\n{} {} {} {} {} {} {} {} {}",
            r.device_id,
            r.public_key,
            r.piece_id,
            r.time,
            r.nonce,
            r.signature,
            r.body_sha256,
            if r.accepted { "accepted" } else { "rejected" },
            r.milli_paise
        ));
    }
    for answer in answers {
        text.push('\n');
        text.push_str(&sha256_hex(answer.as_bytes()));
    }
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::Identity;

    fn receipt() -> Receipt {
        let me = Identity::from_seed(&[7; 32]);
        let signed = me
            .sign("POST", "/v1/work/p1/result", 1_798_560_000, b"answers")
            .unwrap();
        Receipt {
            device_id: "d1".into(),
            public_key: me.public_key(),
            piece_id: "p1".into(),
            time: signed.time,
            nonce: signed.nonce,
            signature: signed.signature,
            body_sha256: sha256_hex(b"answers"),
            accepted: true,
            milli_paise: 1250,
        }
    }

    #[test]
    fn a_kept_receipt_can_be_checked_long_after() {
        assert_eq!(receipt().check(), Ok(()));
    }

    #[test]
    fn a_changed_receipt_is_found() {
        let other = Identity::from_seed(&[8; 32]).public_key();
        for bad in [
            Receipt {
                body_sha256: sha256_hex(b"other"),
                ..receipt()
            },
            Receipt {
                piece_id: "p2".into(),
                ..receipt()
            },
            Receipt {
                time: 1,
                ..receipt()
            },
            Receipt {
                public_key: other,
                ..receipt()
            },
        ] {
            assert_eq!(bad.check(), Err(Refused::BadSignature));
        }
    }

    /// The same receipt and hashes are in ekido-platform, `tests/test_bulk_runs.py`: both sides must agree on every byte.
    #[test]
    fn the_platform_makes_the_same_hashes() {
        let kept = Receipt {
            public_key: "KEY".into(),
            nonce: "0123456789abcdef0123456789abcdef".into(),
            signature: "SIG".into(),
            body_sha256: "b".repeat(64),
            ..receipt()
        };
        let rejected = Receipt {
            accepted: false,
            milli_paise: 0,
            ..kept.clone()
        };
        assert_eq!(
            terms_hash("r1", &"a".repeat(64), 128, 250, ["one", "दो"]),
            "530501cb14cb980718588fbf0ebc47f69de03ec84b5bad8820588aea9de6f657"
        );
        assert_eq!(
            verdict_hash("r1", &[kept, rejected], ["x", "यह"]),
            "19a29dd8e616188812d627544565f2c261f18ebaad154f6ec60a51777a467543"
        );
    }

    #[test]
    fn the_hashes_change_with_everything_they_cover() {
        let terms =
            |max, pay, prompts: &[&str]| terms_hash("r", "m", max, pay, prompts.iter().copied());
        let first = terms(128, 250, &["a", "b"]);
        assert_eq!(first, terms(128, 250, &["a", "b"]));
        for other in [
            terms(64, 250, &["a", "b"]),
            terms(128, 251, &["a", "b"]),
            terms(128, 250, &["b", "a"]),
            terms(128, 250, &["ab"]),
        ] {
            assert_ne!(first, other);
        }
        let verdict = |r: Receipt, answer| verdict_hash("r", &[r], [answer]);
        let first = verdict(receipt(), "x");
        assert_ne!(first, verdict(receipt(), "y"));
        assert_ne!(
            first,
            verdict(
                Receipt {
                    accepted: false,
                    ..receipt()
                },
                "x"
            )
        );
        assert_ne!(
            first,
            verdict(
                Receipt {
                    milli_paise: 0,
                    ..receipt()
                },
                "x"
            )
        );
    }
}
