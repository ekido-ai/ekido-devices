//! Fixed network defaults and editable local settings for Ekido for Windows.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Exact single line from `ekido-workers/provider-kit/allowed_signers`.
/// Compiled into the binary so a compromised website can never swap both the kit and the key.
pub const PINNED_SIGNER_NAMESPACE: &str = "ekido-provider-kit";
pub const PINNED_SIGNER_KEY_B64: &str =
    "AAAAC3NzaC1lZDI1NTE5AAAAIGcMuy0JIpsyofMn5qbLtagxgIvXMJDcf38rrSAajphj";

pub const DEFAULT_KIT_ZIP_URL: &str = "https://ekido.xyz/ekido-provider-kit.zip";
pub const DEFAULT_KIT_SIG_URL: &str = "https://ekido.xyz/ekido-provider-kit.zip.sig";
pub const DEFAULT_COORDINATOR_URL: &str = "wss://api.ekido.xyz/sepolia";
pub const DEFAULT_PRICE_PER_STEP: &str = "0.002";
pub const DEFAULT_RESUME_DELAY_SECS: u64 = 15;
pub const MAX_LOG_LINES: usize = 80;
pub const MAX_KIT_ZIP_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_KIT_SIG_BYTES: u64 = 64 * 1024;
pub const MAX_EXTRACTED_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_EXTRACTED_FILES: usize = 5_000;

/// Settings saved to `%LOCALAPPDATA%\Ekido\settings.json`. Contains no secrets or PC identifiers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub provider_name: String,
    pub coordinator_url: String,
    pub price_per_step: String,
    pub pause_for_games: bool,
    pub extra_games: Vec<String>,
    pub resume_delay_secs: u64,
    /// Public wallet address learned from `join.py` stdout (`0x...`, never the private key).
    pub wallet_address: Option<String>,
    /// Persisted pause choice for bulk inference runs so restarts respect it.
    pub bulk_paused: bool,
}

/// Generates a short unique default name without reading the PC hostname or user name.
pub fn default_provider_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(RandomState::new().build_hasher().finish().to_le_bytes());
    let digest = hasher.finalize();
    format!(
        "Gaming PC {:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2]
    )
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider_name: default_provider_name(),
            coordinator_url: DEFAULT_COORDINATOR_URL.to_string(),
            price_per_step: DEFAULT_PRICE_PER_STEP.to_string(),
            pause_for_games: true,
            extra_games: Vec::new(),
            resume_delay_secs: DEFAULT_RESUME_DELAY_SECS,
            wallet_address: None,
            bulk_paused: false,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut parsed: Self = serde_json::from_str(&raw).unwrap_or_default();
        parsed.sanitize_in_place();
        parsed
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create settings folder: {e}"))?;
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not save settings: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| format!("Could not write settings: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("Could not finish saving settings: {e}"))?;
        Ok(())
    }

    pub fn sanitize_in_place(&mut self) {
        self.provider_name = clean_provider_name(&self.provider_name);
        if self.provider_name.is_empty() {
            self.provider_name = default_provider_name();
        }
        if validate_coordinator_url(&self.coordinator_url).is_err() {
            self.coordinator_url = DEFAULT_COORDINATOR_URL.to_string();
        }
        if validate_price(&self.price_per_step).is_err() {
            self.price_per_step = DEFAULT_PRICE_PER_STEP.to_string();
        }
        self.resume_delay_secs = self.resume_delay_secs.clamp(5, 300);
        self.extra_games = clean_game_list(&self.extra_games);
        self.wallet_address = self
            .wallet_address
            .as_deref()
            .filter(|addr| is_eth_address(addr))
            .map(|addr| addr.to_ascii_lowercase());
    }
}

/// Validates and strips control/bidi characters so provider names match coordinator rules.
pub fn clean_provider_name(raw: &str) -> String {
    // The name is passed to join.ps1: PowerShell 5.1 mangles quotes and backslashes on the way to
    // Python, and a leading dash would be read as an option.
    raw.chars()
        .filter(|c| !c.is_control() && !is_bidi_or_format(*c) && !matches!(c, '"' | '\\'))
        .collect::<String>()
        .trim_start_matches(|c: char| c == '-' || c.is_whitespace())
        .trim_end()
        .chars()
        .take(64)
        .collect()
}

fn is_bidi_or_format(c: char) -> bool {
    matches!(
        c as u32,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF
    )
}

pub fn validate_coordinator_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("wss://") || trimmed.starts_with("ws://")) {
        return Err("Coordinator address must start with wss:// or ws://".to_string());
    }
    if trimmed.contains(char::is_whitespace) || trimmed.len() > 256 {
        return Err("Coordinator address is not valid".to_string());
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

pub fn validate_price(price: &str) -> Result<String, String> {
    let trimmed = price.trim();
    let not_a_number = || "Price must be a number like 0.002".to_string();
    if !trimmed.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err(not_a_number());
    }
    let parsed: f64 = trimmed.parse().map_err(|_| not_a_number())?;
    if !parsed.is_finite() || parsed <= 0.0 || parsed > 1.0 {
        return Err("Price must be more than 0 and at most 1 test USDC per step".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn clean_game_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let exe = item.trim().to_ascii_lowercase();
        if exe.is_empty() || exe.len() > 80 {
            continue;
        }
        if exe.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
            continue;
        }
        let normalized = if exe.ends_with(".exe") {
            exe
        } else {
            format!("{exe}.exe")
        };
        if !out.contains(&normalized) && out.len() < 64 {
            out.push(normalized);
        }
    }
    out
}

pub fn is_eth_address(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn short_wallet(addr: &str) -> String {
    if is_eth_address(addr) {
        format!("{}…{}", &addr[..6], &addr[addr.len() - 4..])
    } else {
        String::new()
    }
}

#[cfg(test)]
pub fn coordinator_http_base(ws_url: &str) -> String {
    ws_url
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1)
        .trim_end_matches('/')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names_and_rejects_bad_urls() {
        assert_eq!(clean_provider_name("  My\u{202E} GPU\n  "), "My GPU");
        assert!(validate_coordinator_url("wss://api.ekido.xyz/sepolia").is_ok());
        assert!(validate_coordinator_url("https://api.ekido.xyz/sepolia").is_err());
        assert!(validate_price("0.002").is_ok());
        assert!(validate_price("0").is_err());
        assert!(validate_price("2.5").is_err());
        assert!(validate_price("1e-3").is_err());
        assert_eq!(clean_provider_name("--my \"best\" PC\\"), "my best PC");
        assert_eq!(
            clean_game_list(&["MyGame".into(), "bad\\path.exe".into(), "cs2.EXE".into()]),
            vec!["mygame.exe", "cs2.exe"]
        );
        assert_eq!(
            short_wallet("0x1234567890abcdef1234567890abcdef1234abcd"),
            "0x1234…abcd"
        );
        assert_eq!(
            coordinator_http_base("wss://api.ekido.xyz/sepolia"),
            "https://api.ekido.xyz/sepolia"
        );
    }

    #[test]
    fn default_name_is_unique_and_clean() {
        let a = default_provider_name();
        let b = default_provider_name();
        assert!(a.starts_with("Gaming PC "));
        assert_eq!(a.len(), "Gaming PC ".len() + 6);
        assert_eq!(clean_provider_name(&a), a);
        assert_ne!(a, b);
    }
}
