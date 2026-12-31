//! Shared state and sanitized snapshot sent to the window.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::bulk::BulkSnapshot;
use crate::config::{self, MAX_LOG_LINES, Settings};
use crate::earnings::EarningsSummary;
use crate::gpu::GpuStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NotInstalled,
    Installing,
    Ready,
    Working,
    Paused,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    Manual,
    Gaming,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub state: State,
    pub detail: String,
    pub install_progress: Option<u8>,
    pub install_stage: Option<String>,
    pub pause_reason: Option<PauseReason>,
    pub active_game: Option<String>,
    pub earnings: EarningsSummary,
    pub settings: SettingsView,
    pub wallet_short: Option<String>,
    pub logs: Vec<String>,
    pub error: Option<String>,
    pub kit_installed: bool,
    pub gpu: GpuStatus,
    pub start_with_windows: bool,
    pub device_linked: bool,
    pub bulk_linked: bool,
    pub bulk: BulkSnapshot,
}

/// Editable non-secret settings exposed to the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SettingsView {
    pub provider_name: String,
    pub coordinator_url: String,
    pub price_per_step: String,
    pub pause_for_games: bool,
    pub extra_games: Vec<String>,
    pub resume_delay_secs: u64,
}

impl From<&Settings> for SettingsView {
    fn from(s: &Settings) -> Self {
        Self {
            provider_name: s.provider_name.clone(),
            coordinator_url: s.coordinator_url.clone(),
            price_per_step: s.price_per_step.clone(),
            pause_for_games: s.pause_for_games,
            extra_games: s.extra_games.clone(),
            resume_delay_secs: s.resume_delay_secs,
        }
    }
}

#[derive(Debug)]
pub struct InnerState {
    pub state: State,
    pub detail: String,
    pub install_progress: Option<u8>,
    pub install_stage: Option<String>,
    pub pause_reason: Option<PauseReason>,
    pub active_game: Option<String>,
    pub kit_installed: bool,
    pub settings: Settings,
    pub earnings: EarningsSummary,
    pub logs: VecDeque<String>,
    pub error: Option<String>,
    /// Last monotonic instant a game was observed, for cooldown hysteresis.
    pub game_last_seen_unix: Option<u64>,
    /// Whether the user clicked Start in this session (auto-resume only acts when true).
    pub want_running: bool,
    pub gpu: GpuStatus,
    pub start_with_windows: bool,
    pub device_linked: bool,
    pub bulk_linked: bool,
    pub bulk: BulkSnapshot,
}

impl InnerState {
    pub fn new(
        settings: Settings,
        earnings: EarningsSummary,
        kit_installed: bool,
        start_with_windows: bool,
        device_linked: bool,
        bulk_linked: bool,
        bulk: BulkSnapshot,
    ) -> Self {
        let (state, detail) = if kit_installed {
            (State::Paused, "Ready to start earning".to_string())
        } else {
            (
                State::NotInstalled,
                "Install the signed Ekido provider kit to begin.".to_string(),
            )
        };
        Self {
            state,
            detail,
            install_progress: None,
            install_stage: None,
            pause_reason: None,
            active_game: None,
            kit_installed,
            settings,
            earnings,
            logs: VecDeque::with_capacity(MAX_LOG_LINES),
            error: None,
            game_last_seen_unix: None,
            want_running: false,
            gpu: GpuStatus::Unavailable,
            start_with_windows,
            device_linked,
            bulk_linked,
            bulk,
        }
    }

    pub fn push_log(&mut self, line: &str) {
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        let clean = hide_home(&redact_secrets(line.trim()), &home);
        if clean.is_empty() {
            return;
        }
        let clipped: String = clean.chars().take(240).collect();
        if self.logs.len() >= MAX_LOG_LINES {
            self.logs.pop_front();
        }
        self.logs.push_back(clipped);
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            state: self.state,
            detail: self.detail.clone(),
            install_progress: self.install_progress,
            install_stage: self.install_stage.clone(),
            pause_reason: self.pause_reason,
            active_game: self.active_game.clone(),
            earnings: self.earnings.clone(),
            settings: SettingsView::from(&self.settings),
            wallet_short: self
                .settings
                .wallet_address
                .as_deref()
                .map(config::short_wallet)
                .filter(|s| !s.is_empty()),
            logs: self.logs.iter().cloned().collect(),
            error: self.error.clone(),
            kit_installed: self.kit_installed,
            gpu: self.gpu.clone(),
            start_with_windows: self.start_with_windows,
            device_linked: self.device_linked,
            bulk_linked: self.bulk_linked,
            bulk: self.bulk.clone(),
        }
    }
}

pub type SharedState = Arc<Mutex<InnerState>>;

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The kit prints paths under the user's folder, which holds the owner's name.
fn hide_home(line: &str, home: &str) -> String {
    if home.len() > 3 {
        line.replace(home, "~")
    } else {
        line.to_string()
    }
}

/// Strips known secret patterns so credentials can never appear in logs or the window.
pub fn redact_secrets(input: &str) -> String {
    use regex_lite::Regex;
    use std::sync::OnceLock;

    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        vec![
            (Regex::new(r"(?i)0x[0-9a-f]{64}\b").unwrap(), "[redacted-key]"),
            (Regex::new(r"AGE-SECRET-KEY-[A-Z0-9]{20,}").unwrap(), "[redacted-key]"),
            (Regex::new(r"(?i)Bearer\s+[A-Za-z0-9._~+/-]+=*").unwrap(), "Bearer [redacted]"),
            (
                Regex::new(r"\b(?:ek_live_|ek_test_|sk-|ghp_|gho_|github_pat_)[A-Za-z0-9_-]{8,}").unwrap(),
                "[redacted-token]",
            ),
            (
                Regex::new(r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b").unwrap(),
                "[redacted-token]",
            ),
            (
                Regex::new(r#"(?i)\bekido_session\s*=\s*[^\s;,"']+"#).unwrap(),
                "ekido_session=[redacted]",
            ),
            (
                Regex::new(r#"(?i)\b(password|passwd|secret|api[_-]?key|access[_-]?token|refresh[_-]?token|token|cookie|authorization)\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#).unwrap(),
                "$1=[redacted]",
            ),
        ]
    });

    let mut out = input.to_string();
    for (re, replacement) in patterns {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Extracts the first public Ethereum address (`0x` + 40 hex chars) from a log line.
pub fn extract_wallet_address(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    for i in 0..bytes.len().saturating_sub(41) {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_hexdigit();
            let body_ok = bytes[i + 2..i + 42].iter().all(|b| b.is_ascii_hexdigit());
            let next_ok = i + 42 == bytes.len() || !bytes[i + 42].is_ascii_hexdigit();
            if prev_ok && body_ok && next_ok {
                return Some(line[i..i + 42].to_ascii_lowercase());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_the_owner_folder() {
        assert_eq!(
            hide_home(r"Key is in C:\Users\asha\.ekido", r"C:\Users\asha"),
            r"Key is in ~\.ekido"
        );
        assert_eq!(hide_home("unchanged", ""), "unchanged");
    }

    #[test]
    fn redacts_bare_session_and_quoted_secrets() {
        let out = redact_secrets(
            r#"ekido_session=abc123def456; token="quoted secret value" password='my pass'"#,
        );
        assert!(!out.contains("abc123def456"));
        assert!(!out.contains("quoted secret value"));
        assert!(!out.contains("my pass"));
        assert!(out.contains("ekido_session=[redacted]"));
        assert!(out.contains("token=[redacted]"));
        assert!(out.contains("password=[redacted]"));
    }

    #[test]
    fn redacts_private_keys_but_keeps_addresses() {
        let key = format!("0x{}", "ab".repeat(32));
        let line = format!("key={key} wallet=0x1234567890abcdef1234567890abcdef1234abcd");
        let clean = redact_secrets(&line);
        assert!(!clean.contains(&key));
        assert!(clean.contains("[redacted-key]"));
        assert!(clean.contains("0x1234567890abcdef1234567890abcdef1234abcd"));
        assert_eq!(
            extract_wallet_address(&line).as_deref(),
            Some("0x1234567890abcdef1234567890abcdef1234abcd")
        );
    }

    #[test]
    fn redacts_tokens_bearer_and_age_keys() {
        let line = "Authorization: Bearer abc.def.ghi token=supersecret ek_live_1234567890 AGE-SECRET-KEY-1ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let clean = redact_secrets(line);
        assert!(!clean.contains("abc.def.ghi"));
        assert!(!clean.contains("supersecret"));
        assert!(!clean.contains("ek_live_1234567890"));
        assert!(!clean.contains("AGE-SECRET-KEY-1"));
        assert!(clean.contains("Authorization=[redacted]"));
        assert!(clean.contains("token=[redacted]"));
        assert!(clean.contains("[redacted-token]"));
        assert!(clean.contains("[redacted-key]"));
        assert_eq!(
            redact_secrets("sent Bearer abc.def.ghi"),
            "sent Bearer [redacted]"
        );
    }
}
