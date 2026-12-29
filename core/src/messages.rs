//! The JSON a device and the server exchange. Unknown fields from a device are refused, so a typo is found at once.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Join {
    pub invite: String,
    pub public_key: String,
    pub platform: Platform,
    pub app_version: String,
    /// For example "Pixel 8a, 8 GB". Seen by us only.
    pub hardware: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Joined {
    pub device_id: String,
}

/// What the phone measures. The app decides to stop by itself; the server refuses work to a phone that should have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub charging: bool,
    pub unmetered: bool,
    pub battery_percent: u8,
    /// Tenths of a degree, as Android reports it: 365 is 36.5 °C.
    pub battery_temp_dc: i32,
}

impl Condition {
    pub const TOO_WARM_DC: i32 = 400;

    pub fn may_work(&self) -> bool {
        self.charging && self.unmetered && self.battery_temp_dc < Self::TOO_WARM_DC
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest {
    pub condition: Condition,
    /// SHA-256 of the model files already on the device. The server prefers work that needs no download.
    pub models: Vec<String>,
    /// The pieces already in the phone's hands, when it wants one more. A phone with a fast chip answers many rows at once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bulk,
    Check,
    Live,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub sha256: String,
    pub bytes: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub index: u32,
    /// The finished prompt. The device adds nothing to it.
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub piece_id: String,
    /// Changes each time the piece is handed out. A result with an old number is refused.
    pub lease: u32,
    pub kind: Kind,
    /// What the owner sees, for example "Writing product descriptions". Never a customer's text or name.
    pub label: String,
    pub deadline_seconds: u32,
    pub max_tokens: u32,
    pub model: Model,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub index: u32,
    pub text: String,
    pub tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PieceResult {
    pub lease: u32,
    pub answers: Vec<Answer>,
    pub milliseconds: u64,
    pub condition: Condition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub lease: u32,
    pub reason: ReleaseReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseReason {
    Unplugged,
    Network,
    Warm,
    Paused,
    Error,
}

/// Money is in thousandths of a paisa, because one short row earns a quarter of a paisa.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earned {
    pub pieces: u32,
    pub rows: u32,
    pub milli_paise: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub device_id: String,
    pub today: Earned,
    pub week: Earned,
    pub total: Earned,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition() -> Condition {
        Condition {
            charging: true,
            unmetered: true,
            battery_percent: 60,
            battery_temp_dc: 330,
        }
    }

    #[test]
    fn a_phone_works_only_on_the_charger_on_wifi_and_cool() {
        assert!(condition().may_work());
        for bad in [
            Condition {
                charging: false,
                ..condition()
            },
            Condition {
                unmetered: false,
                ..condition()
            },
            Condition {
                battery_temp_dc: Condition::TOO_WARM_DC,
                ..condition()
            },
        ] {
            assert!(!bad.may_work());
        }
    }

    #[test]
    fn an_unknown_field_from_a_device_is_refused() {
        let good = serde_json::to_value(LeaseRequest {
            condition: condition(),
            models: vec![],
            held: vec![],
        })
        .unwrap();
        assert!(serde_json::from_value::<LeaseRequest>(good.clone()).is_ok());
        let mut bad = good;
        bad["extra"] = 1.into();
        assert!(serde_json::from_value::<LeaseRequest>(bad).is_err());
    }
}
