//! Bulk inference client for Ekido for Windows (`docs/api/devices-v1.md`).
//! Reuses `ekido-devices-core` for all wire types, Ed25519 signing, and model SHA-256 checks.
//! Never logs or displays the device key seed or customer row prompts.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use chrono::DateTime;
use ekido_devices_core::files;
use ekido_devices_core::messages::{
    Answer, Condition, Earned, Join, Joined, LeaseRequest, Me, Model, Piece, PieceResult, Platform,
    Release, ReleaseReason, Row,
};
use ekido_devices_core::signing::{
    HEADER_DEVICE, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIME, Identity,
};
use serde::{Deserialize, Serialize};

use crate::platform::dpapi;

/// Default live devices endpoint (matches `android/app/build.gradle.kts`).
pub const DEFAULT_SERVER_URL: &str = "https://api.ekido.xyz/devices";

/// Safe GPU ceiling before releasing a bulk piece as `warm`.
pub const GPU_TOO_WARM_C: u32 = 82;

/// Backoff curve after HTTP 204 ("nothing to do"): 30s -> 60s -> 120s.
pub const BACKOFF_MIN_SECS: u64 = 30;
pub const BACKOFF_MAX_SECS: u64 = 120;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const KEY_FILE: &str = "device-key.bin";
const META_FILE: &str = "device.json";
const MODELS_DIR: &str = "models";
const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_ENGINE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Current bulk worker status shown in the Earn screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BulkSnapshot {
    pub joined: bool,
    pub device_id: Option<String>,
    pub paused: bool,
    pub engine_ready: bool,
    pub status: String,
    pub active_label: Option<String>,
    pub today_milli_paise: u64,
    pub week_milli_paise: u64,
    pub total_milli_paise: u64,
    pub today_pieces: u32,
    pub total_pieces: u32,
    pub today_rows: u32,
    pub total_rows: u32,
    pub error: Option<String>,
}

impl Default for BulkSnapshot {
    fn default() -> Self {
        Self {
            joined: false,
            device_id: None,
            paused: false,
            engine_ready: false,
            status: "Not joined yet".to_string(),
            active_label: None,
            today_milli_paise: 0,
            week_milli_paise: 0,
            total_milli_paise: 0,
            today_pieces: 0,
            total_pieces: 0,
            today_rows: 0,
            total_rows: 0,
            error: None,
        }
    }
}

impl BulkSnapshot {
    pub fn apply_me(&mut self, me: &Me) {
        self.device_id = Some(me.device_id.clone());
        self.joined = true;
        self.today_milli_paise = me.today.milli_paise;
        self.week_milli_paise = me.week.milli_paise;
        self.total_milli_paise = me.total.milli_paise;
        self.today_pieces = me.today.pieces;
        self.total_pieces = me.total.pieces;
        self.today_rows = me.today.rows;
        self.total_rows = me.total.rows;
    }

    pub fn today_paise(&self) -> u64 {
        milli_paise_to_paise(self.today_milli_paise)
    }
}

/// Converts thousandths of a paisa to whole paise without rounding up.
pub fn milli_paise_to_paise(milli_paise: u64) -> u64 {
    milli_paise / 1_000
}

/// Formats thousandths of a paisa for display (e.g. `250` -> `"₹0.0025"`, `212000` -> `"₹2.12"`).
pub fn format_milli_paise(milli_paise: u64) -> String {
    let paise = milli_paise / 1_000;
    let rem = milli_paise % 1_000;
    if paise == 0 && rem > 0 {
        // Show tiny test amounts honestly instead of hiding them behind ₹0.00.
        let frac = format!("{:03}", rem);
        let trimmed = frac.trim_end_matches('0');
        format!("₹0.00{trimmed}")
    } else {
        format!("₹{}.{:02}", paise / 100, paise % 100)
    }
}

/// Non-secret device registration metadata persisted in `%LOCALAPPDATA%\Ekido\device.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceMeta {
    pub device_id: String,
    pub server_url: String,
}

impl DeviceMeta {
    pub fn load(data_dir: &Path) -> Option<Self> {
        let raw = fs::read_to_string(data_dir.join(META_FILE)).ok()?;
        let parsed: Self = serde_json::from_str(&raw).ok()?;
        if parsed.device_id.is_empty() || validate_server_url(&parsed.server_url).is_err() {
            return None;
        }
        Some(parsed)
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(data_dir).map_err(|e| format!("Could not create data folder: {e}"))?;
        let path = data_dir.join(META_FILE);
        let tmp = data_dir.join("device.json.tmp");
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Could not save device info: {e}"))?;
        fs::write(&tmp, body).map_err(|e| format!("Could not write device info: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("Could not finish saving device info: {e}"))?;
        Ok(())
    }
}

/// Picks the configured bulk server URL (`EKIDO_DEVICES_URL` override or live default).
pub fn server_url() -> String {
    if let Ok(custom) = std::env::var("EKIDO_DEVICES_URL")
        && let Ok(clean) = validate_server_url(&custom)
    {
        return clean;
    }
    DEFAULT_SERVER_URL.to_string()
}

/// Accepts only `https://`, or loopback `http://127.0.0.1` / `http://localhost` for `fake/phones.mjs`.
pub fn validate_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let ok = (trimmed.starts_with("https://")
        || trimmed.starts_with("http://127.0.0.1:")
        || trimmed == "http://127.0.0.1"
        || trimmed.starts_with("http://localhost:")
        || trimmed == "http://localhost")
        && !trimmed.contains(char::is_whitespace)
        && trimmed.len() <= 256;
    if !ok {
        return Err(
            "Bulk server address must use https:// (or localhost for testing).".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

/// Validates a model download URL (HTTPS, or loopback for local `fake/phones.mjs`).
pub fn validate_model_url(raw: &str) -> Result<(), String> {
    validate_server_url(raw).map(|_| ())
}

/// Rejects path traversal in `piece_id`.
pub fn valid_piece_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Rejects non-SHA-256 filenames before writing to disk.
pub fn valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Next backoff wait after HTTP 204: 30s -> 60s -> 120s (capped).
pub fn next_backoff_secs(current: u64) -> u64 {
    if current < BACKOFF_MIN_SECS {
        BACKOFF_MIN_SECS
    } else {
        (current.saturating_mul(2)).min(BACKOFF_MAX_SECS)
    }
}

/// Loads or creates the persistent Ed25519 identity sealed with Windows DPAPI.
pub fn load_or_create_identity(data_dir: &Path) -> Result<Identity, String> {
    let key_path = data_dir.join(KEY_FILE);
    if let Ok(sealed) = fs::read(&key_path)
        && let Some(plain) = dpapi::open(&sealed)
        && let Ok(seed) = <[u8; 32]>::try_from(plain.as_slice())
    {
        return Ok(Identity::from_seed(&seed));
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("Could not create data folder: {e}"))?;
    let id = Identity::create().map_err(|e| format!("Could not create device key: {e}"))?;
    let sealed = dpapi::seal(&id.seed())
        .ok_or_else(|| "Could not protect the device key with Windows.".to_string())?;
    let tmp = data_dir.join("device-key.bin.tmp");
    fs::write(&tmp, sealed).map_err(|e| format!("Could not save device key: {e}"))?;
    fs::rename(&tmp, &key_path).map_err(|e| format!("Could not finish saving device key: {e}"))?;
    Ok(id)
}

/// Builds a generic hardware label without hostname or user name.
pub fn hardware_label(gpu_name: Option<&str>) -> String {
    match gpu_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(gpu) => format!("Windows PC, {gpu}"),
        None => "Windows PC, CPU".to_string(),
    }
}

/// Builds a `Condition` following the PC rule in `docs/api/devices-v1.md`:
/// - Desktop (no battery): sends `charging: true, unmetered: true` and leaves battery fields out.
/// - Laptop (battery present): reports real AC status and battery percent, omitting unavailable temp.
pub fn current_condition() -> Condition {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status = SYSTEM_POWER_STATUS {
            ACLineStatus: 255,
            BatteryFlag: 255,
            BatteryLifePercent: 255,
            SystemStatusFlag: 0,
            BatteryLifeTime: 0,
            BatteryFullLifeTime: 0,
        };
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        if ok != 0 {
            return condition_from_power_status(
                status.ACLineStatus,
                status.BatteryFlag,
                status.BatteryLifePercent,
            );
        }
    }
    Condition {
        charging: true,
        unmetered: true,
        battery_percent: None,
        battery_temp_dc: None,
    }
}

/// Pure conversion from Win32 `SYSTEM_POWER_STATUS` fields for unit testing.
pub fn condition_from_power_status(
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
) -> Condition {
    let no_battery = (battery_flag & 128) != 0 || battery_life_percent == 255;
    if no_battery {
        return Condition {
            charging: true,
            unmetered: true,
            battery_percent: None,
            battery_temp_dc: None,
        };
    }
    let charging = match ac_line_status {
        1 => true,
        0 => false,
        _ => true,
    };
    Condition {
        charging,
        unmetered: true,
        battery_percent: Some(battery_life_percent.min(100)),
        battery_temp_dc: None,
    }
}

/// Locates `ekido-engine.exe` next to this executable, or uses `EKIDO_ENGINE_BIN` for testing.
pub fn find_engine_binary() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("EKIDO_ENGINE_BIN") {
        let p = PathBuf::from(override_path);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let beside = exe.parent()?.join("ekido-engine.exe");
    beside.is_file().then_some(beside)
}

/// Returns the SHA-256 names of `.gguf` files currently stored in `%LOCALAPPDATA%\Ekido\models`.
pub fn list_cached_models(data_dir: &Path) -> Vec<String> {
    let dir = data_dir.join(MODELS_DIR);
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("gguf") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && valid_sha256_hex(stem)
        {
            out.push(stem.to_string());
        }
    }
    out.sort();
    out
}

/// Downloads (if needed) and strictly verifies a model file with `ekido_devices_core::files::matches`.
/// Deletes corrupt or oversized files immediately and never returns an unverified path.
pub fn ensure_verified_model(data_dir: &Path, model: &Model) -> Result<PathBuf, String> {
    if !valid_sha256_hex(&model.sha256) {
        return Err("Server sent an invalid model hash.".to_string());
    }
    if model.bytes == 0 || model.bytes > MAX_DOWNLOAD_BYTES {
        return Err("Server sent an invalid model size.".to_string());
    }
    validate_model_url(&model.url)?;

    let models_dir = data_dir.join(MODELS_DIR);
    fs::create_dir_all(&models_dir).map_err(|e| format!("Could not create models folder: {e}"))?;
    let target = models_dir.join(format!("{}.gguf", model.sha256));

    if target.is_file() {
        if verify_model_file(&target, &model.sha256, model.bytes)? {
            return Ok(target);
        }
        let _ = fs::remove_file(&target);
    }

    let part = models_dir.join(format!("{}.gguf.part", model.sha256));
    let _ = fs::remove_file(&part);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .build();
    let resp = agent
        .get(&model.url)
        .call()
        .map_err(|e| format!("Could not download model: {e}"))?;
    let mut reader = resp.into_reader().take(model.bytes + 1);
    let mut out = File::create(&part).map_err(|e| format!("Could not write model file: {e}"))?;
    let copied = std::io::copy(&mut reader, &mut out);
    drop(out);
    if let Err(e) = copied {
        let _ = fs::remove_file(&part);
        return Err(format!("Could not finish downloading model: {e}"));
    }

    let ok = match verify_model_file(&part, &model.sha256, model.bytes) {
        Ok(valid) => valid,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };
    if !ok {
        let _ = fs::remove_file(&part);
        return Err("Downloaded model failed SHA-256 verification and was deleted.".to_string());
    }

    fs::rename(&part, &target).map_err(|e| {
        let _ = fs::remove_file(&part);
        format!("Could not save verified model: {e}")
    })?;
    Ok(target)
}

pub fn verify_model_file(path: &Path, sha256: &str, bytes: u64) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| format!("Could not open model file: {e}"))?;
    files::matches(BufReader::new(file), sha256, bytes)
        .map_err(|e| format!("Could not verify model file: {e}"))
}

/// Signed HTTP client speaking `devices-v1`.
pub struct BulkClient {
    base_url: String,
    identity: Identity,
    agent: ureq::Agent,
    clock_offset_secs: AtomicI64,
}

#[derive(Debug)]
pub enum LeaseOutcome {
    Piece(Piece),
    Empty,
    RetryAfter(u64),
    NotAllowed(String),
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    detail: String,
}

impl BulkClient {
    pub fn new(base_url: String, identity: Identity) -> Result<Self, String> {
        let clean = validate_server_url(&base_url)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(45))
            .timeout_write(Duration::from_secs(30))
            .build();
        Ok(Self {
            base_url: clean,
            identity,
            agent,
            clock_offset_secs: AtomicI64::new(0),
        })
    }

    fn now_secs(&self) -> i64 {
        let local = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        local.saturating_add(self.clock_offset_secs.load(Ordering::Relaxed))
    }

    fn update_clock(&self, date_header: Option<&str>) {
        let Some(raw) = date_header else {
            return;
        };
        if let Ok(dt) = DateTime::parse_from_rfc2822(raw) {
            let local = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let offset = dt.timestamp().saturating_sub(local);
            self.clock_offset_secs.store(offset, Ordering::Relaxed);
        }
    }

    fn signed_request(
        &self,
        method: &str,
        path: &str,
        device_header: &str,
        body: &[u8],
    ) -> Result<ureq::Request, String> {
        let signed = self
            .identity
            .sign(method, path, self.now_secs(), body)
            .map_err(|e| format!("Could not sign request: {e}"))?;
        let url = format!("{}{path}", self.base_url);
        let req = self
            .agent
            .request(method, &url)
            .set(HEADER_DEVICE, device_header)
            .set(HEADER_TIME, &signed.time.to_string())
            .set(HEADER_NONCE, &signed.nonce)
            .set(HEADER_SIGNATURE, &signed.signature);
        if body.is_empty() {
            Ok(req)
        } else {
            Ok(req.set("Content-Type", "application/json"))
        }
    }

    pub fn join(&self, invite: &str, hardware: &str) -> Result<Joined, String> {
        let clean_invite = invite.trim();
        if clean_invite.is_empty() {
            return Err("Enter your invite code.".to_string());
        }
        let path = "/v1/devices/join";
        let payload = Join {
            invite: clean_invite.to_string(),
            public_key: self.identity.public_key(),
            platform: Platform::Windows,
            app_version: APP_VERSION.to_string(),
            hardware: hardware.to_string(),
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|e| format!("Could not encode join request: {e}"))?;
        let req = self.signed_request("POST", path, "new", &body)?;
        match req.send_bytes(&body) {
            Ok(resp) => {
                self.update_clock(resp.header("Date"));
                resp.into_json::<Joined>()
                    .map_err(|e| format!("Could not read join response: {e}"))
            }
            Err(ureq::Error::Status(status, resp)) => {
                self.update_clock(resp.header("Date"));
                Err(friendly_status_error(status, resp))
            }
            Err(ureq::Error::Transport(t)) => Err(format!("Could not reach bulk server: {t}")),
        }
    }

    pub fn me(&self, device_id: &str) -> Result<Me, String> {
        let path = "/v1/devices/me";
        let req = self.signed_request("GET", path, device_id, &[])?;
        match req.call() {
            Ok(resp) => {
                self.update_clock(resp.header("Date"));
                resp.into_json::<Me>()
                    .map_err(|e| format!("Could not read bulk earnings: {e}"))
            }
            Err(ureq::Error::Status(status, resp)) => {
                self.update_clock(resp.header("Date"));
                Err(friendly_status_error(status, resp))
            }
            Err(ureq::Error::Transport(t)) => Err(format!("Could not reach bulk server: {t}")),
        }
    }

    pub fn lease(
        &self,
        device_id: &str,
        condition: Condition,
        models: Vec<String>,
        held: Vec<String>,
    ) -> Result<LeaseOutcome, String> {
        let path = "/v1/work/lease";
        let body = serde_json::to_vec(&LeaseRequest {
            condition,
            models,
            held,
        })
        .map_err(|e| format!("Could not encode lease request: {e}"))?;
        let req = self.signed_request("POST", path, device_id, &body)?;
        match req.send_bytes(&body) {
            Ok(resp) => {
                self.update_clock(resp.header("Date"));
                if resp.status() == 204 {
                    return Ok(LeaseOutcome::Empty);
                }
                let piece = resp
                    .into_json::<Piece>()
                    .map_err(|e| format!("Could not read work piece: {e}"))?;
                Ok(LeaseOutcome::Piece(piece))
            }
            Err(ureq::Error::Status(429, resp)) => {
                self.update_clock(resp.header("Date"));
                let wait = resp
                    .header("Retry-After")
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(BACKOFF_MIN_SECS)
                    .clamp(5, BACKOFF_MAX_SECS);
                Ok(LeaseOutcome::RetryAfter(wait))
            }
            Err(ureq::Error::Status(409, resp)) => {
                self.update_clock(resp.header("Date"));
                Ok(LeaseOutcome::NotAllowed(friendly_status_error(409, resp)))
            }
            Err(ureq::Error::Status(status, resp)) => {
                self.update_clock(resp.header("Date"));
                Err(friendly_status_error(status, resp))
            }
            Err(ureq::Error::Transport(t)) => Err(format!("Could not reach bulk server: {t}")),
        }
    }

    pub fn submit_result(
        &self,
        device_id: &str,
        piece_id: &str,
        result: &PieceResult,
    ) -> Result<(), String> {
        if !valid_piece_id(piece_id) {
            return Err("Invalid piece id.".to_string());
        }
        let path = format!("/v1/work/{piece_id}/result");
        let body = serde_json::to_vec(result)
            .map_err(|e| format!("Could not encode piece result: {e}"))?;
        let req = self.signed_request("POST", &path, device_id, &body)?;
        match req.send_bytes(&body) {
            Ok(resp) => {
                self.update_clock(resp.header("Date"));
                Ok(())
            }
            Err(ureq::Error::Status(status, resp)) => {
                self.update_clock(resp.header("Date"));
                Err(friendly_status_error(status, resp))
            }
            Err(ureq::Error::Transport(t)) => Err(format!("Could not send bulk result: {t}")),
        }
    }

    pub fn release_piece(
        &self,
        device_id: &str,
        piece_id: &str,
        lease: u32,
        reason: ReleaseReason,
    ) -> Result<(), String> {
        if !valid_piece_id(piece_id) {
            return Err("Invalid piece id.".to_string());
        }
        let path = format!("/v1/work/{piece_id}/release");
        let body = serde_json::to_vec(&Release { lease, reason })
            .map_err(|e| format!("Could not encode release request: {e}"))?;
        let req = self.signed_request("POST", &path, device_id, &body)?;
        match req.send_bytes(&body) {
            Ok(resp) => {
                self.update_clock(resp.header("Date"));
                Ok(())
            }
            Err(ureq::Error::Status(409, resp)) => {
                // Lease already ended on the server; safe to ignore when giving it back.
                self.update_clock(resp.header("Date"));
                Ok(())
            }
            Err(ureq::Error::Status(status, resp)) => {
                self.update_clock(resp.header("Date"));
                Err(friendly_status_error(status, resp))
            }
            Err(ureq::Error::Transport(t)) => Err(format!("Could not release piece: {t}")),
        }
    }
}

fn friendly_status_error(status: u16, resp: ureq::Response) -> String {
    let body = resp.into_string().unwrap_or_default();
    if let Ok(err) = serde_json::from_str::<ErrorBody>(&body) {
        return match err.error.as_str() {
            "INVITE_INVALID" => "That invite code isn't valid or was already used.".to_string(),
            "DEVICE_BLOCKED" => "This PC is paused from bulk runs by Ekido.".to_string(),
            "BAD_SIGNATURE" => "Device signature was rejected. Check your PC clock.".to_string(),
            "LEASE_ENDED" => "That piece's deadline passed before it could finish.".to_string(),
            "NOT_ALLOWED_NOW" => "This PC isn't allowed to take a piece right now.".to_string(),
            "RESULT_INVALID" => "The answers didn't match the piece rules.".to_string(),
            "SLOW_DOWN" => "Too many requests — waiting before trying again.".to_string(),
            code if !err.detail.is_empty() => format!("{code}: {}", err.detail),
            code if !code.is_empty() => format!("Server refused request ({status}: {code})."),
            _ => format!("Server refused request ({status})."),
        };
    }
    format!("Server refused request ({status}).")
}

#[derive(Serialize)]
struct EngineRequest<'a> {
    model_path: &'a str,
    max_tokens: u32,
    rows: &'a [Row],
}

#[derive(Deserialize)]
struct EngineResponse {
    answers: Vec<Answer>,
}

/// Checks that every row is answered once, in exact order, within `max_tokens`.
pub fn validate_answers(rows: &[Row], max_tokens: u32, answers: &[Answer]) -> Result<(), String> {
    if answers.len() != rows.len() {
        return Err(format!(
            "Engine returned {} answers for {} rows.",
            answers.len(),
            rows.len()
        ));
    }
    for (row, answer) in rows.iter().zip(answers.iter()) {
        if answer.index != row.index {
            return Err("Engine returned answers out of order.".to_string());
        }
        if answer.tokens > max_tokens {
            return Err(format!(
                "Answer exceeded max_tokens ({} > {max_tokens}).",
                answer.tokens
            ));
        }
    }
    Ok(())
}

/// Runs the local `ekido-engine.exe` helper against a verified model file, checking `should_stop`
/// so games, manual pause, GPU heat, or a starting training job interrupt inference right away.
pub fn run_engine(
    engine_bin: &Path,
    model_path: &Path,
    piece: &Piece,
    mut should_stop: impl FnMut() -> Option<ReleaseReason>,
) -> Result<(Vec<Answer>, u64), EngineAbort> {
    let payload = serde_json::to_string(&EngineRequest {
        model_path: &model_path.to_string_lossy(),
        max_tokens: piece.max_tokens,
        rows: &piece.rows,
    })
    .map_err(|e| EngineAbort::Failed(format!("Could not encode engine input: {e}")))?;

    let mut cmd = Command::new(engine_bin);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| EngineAbort::Failed(format!("Could not start bulk engine: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{payload}");
    }

    let deadline = Duration::from_secs(piece.deadline_seconds.max(10).into());
    loop {
        if let Some(reason) = should_stop() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EngineAbort::Released(reason));
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let msg = child
                        .stderr
                        .take()
                        .map(|r| {
                            let mut buf = String::new();
                            let _ = r.take(512).read_to_string(&mut buf);
                            buf.trim().to_string()
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("Engine stopped ({status})."));
                    return Err(EngineAbort::Failed(msg));
                }
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| EngineAbort::Failed("Engine produced no output.".to_string()))?;
                let mut line = String::new();
                let mut reader = BufReader::new(stdout.take(MAX_ENGINE_OUTPUT_BYTES as u64));
                reader.read_line(&mut line).map_err(|e| {
                    EngineAbort::Failed(format!("Could not read engine output: {e}"))
                })?;
                let parsed: EngineResponse = serde_json::from_str(line.trim()).map_err(|e| {
                    EngineAbort::Failed(format!("Engine returned invalid JSON: {e}"))
                })?;
                validate_answers(&piece.rows, piece.max_tokens, &parsed.answers)
                    .map_err(EngineAbort::Failed)?;
                let elapsed_ms = started.elapsed().as_millis() as u64;
                return Ok((parsed.answers, elapsed_ms));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(EngineAbort::Failed(format!("Engine check failed: {e}")));
            }
        }
    }
}

#[derive(Debug)]
pub enum EngineAbort {
    Released(ReleaseReason),
    Failed(String),
}

/// Joins this PC with an invite code and persists non-secret metadata on success.
pub fn join_device(
    data_dir: &Path,
    invite: &str,
    gpu_name: Option<&str>,
) -> Result<(DeviceMeta, Me), String> {
    let identity = load_or_create_identity(data_dir)?;
    let url = server_url();
    let client = BulkClient::new(url.clone(), identity)?;
    let joined = client.join(invite, &hardware_label(gpu_name))?;
    let meta = DeviceMeta {
        device_id: joined.device_id,
        server_url: url,
    };
    meta.save(data_dir)?;
    let me = client.me(&meta.device_id).unwrap_or(Me {
        device_id: meta.device_id.clone(),
        today: Earned::default(),
        week: Earned::default(),
        total: Earned::default(),
    });
    Ok((meta, me))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekido_devices_core::signing::verify;

    #[test]
    fn desktop_condition_omits_battery_fields() {
        let desktop = condition_from_power_status(255, 128, 255);
        assert!(desktop.may_work());
        assert!(!desktop.has_battery_readings());
        assert_eq!(
            serde_json::to_string(&desktop).unwrap(),
            r#"{"charging":true,"unmetered":true}"#
        );
    }

    #[test]
    fn laptop_condition_stops_when_unplugged() {
        let unplugged = condition_from_power_status(0, 1, 55);
        assert!(!unplugged.may_work());
        assert_eq!(unplugged.battery_percent, Some(55));
        assert_eq!(unplugged.battery_temp_dc, None);

        let plugged = condition_from_power_status(1, 9, 82);
        assert!(plugged.may_work());
        assert_eq!(plugged.battery_percent, Some(82));
    }

    #[test]
    fn formats_milli_paise_honestly() {
        assert_eq!(format_milli_paise(0), "₹0.00");
        assert_eq!(format_milli_paise(250), "₹0.0025");
        assert_eq!(format_milli_paise(4_000), "₹0.04");
        assert_eq!(format_milli_paise(212_000), "₹2.12");
        assert_eq!(milli_paise_to_paise(212_999), 212);
    }

    #[test]
    fn rejects_bad_urls_hashes_and_piece_ids() {
        assert!(validate_server_url("https://api.ekido.xyz/devices").is_ok());
        assert!(validate_server_url("http://127.0.0.1:8030").is_ok());
        assert!(validate_server_url("http://example.com").is_err());
        assert!(validate_server_url("https://api.ekido.xyz/devices bad").is_err());
        assert!(valid_piece_id("11111111-2222-3333-4444-555555555555"));
        assert!(!valid_piece_id("../me"));
        assert!(!valid_sha256_hex("not-a-hash"));
        assert!(valid_sha256_hex(&"a".repeat(64)));
    }

    #[test]
    fn backoff_curve_matches_contract() {
        assert_eq!(next_backoff_secs(0), 30);
        assert_eq!(next_backoff_secs(30), 60);
        assert_eq!(next_backoff_secs(60), 120);
        assert_eq!(next_backoff_secs(120), 120);
    }

    #[test]
    fn validates_answers_strictly() {
        let rows = vec![
            Row {
                index: 0,
                prompt: "a".into(),
            },
            Row {
                index: 1,
                prompt: "b".into(),
            },
        ];
        let good = vec![
            Answer {
                index: 0,
                text: "ok".into(),
                tokens: 1,
            },
            Answer {
                index: 1,
                text: "yes".into(),
                tokens: 1,
            },
        ];
        assert!(validate_answers(&rows, 16, &good).is_ok());
        let wrong_order = vec![good[1].clone(), good[0].clone()];
        assert!(validate_answers(&rows, 16, &wrong_order).is_err());
        let too_long = vec![
            Answer {
                index: 0,
                text: "x".into(),
                tokens: 17,
            },
            good[1].clone(),
        ];
        assert!(validate_answers(&rows, 16, &too_long).is_err());
        assert!(validate_answers(&rows, 16, &good[..1]).is_err());
    }

    #[test]
    fn verify_model_file_rejects_mismatch() {
        let dir = std::env::temp_dir().join(format!("ekido-bulk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.gguf");
        fs::write(&file, b"hello-model").unwrap();
        let sha = files::sha256_hex(b"hello-model");
        assert!(verify_model_file(&file, &sha, 11).unwrap());
        assert!(!verify_model_file(&file, &sha, 12).unwrap());
        assert!(!verify_model_file(&file, &"0".repeat(64), 11).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn signed_headers_verify_with_shared_core() {
        let id = Identity::from_seed(&[42; 32]);
        let body = br#"{"invite":"test-invite"}"#;
        let signed = id
            .sign("POST", "/v1/devices/join", 1_798_560_000, body)
            .unwrap();
        assert_eq!(
            verify(
                &id.public_key(),
                "POST",
                "/v1/devices/join",
                &signed,
                body,
                1_798_560_010
            ),
            Ok(())
        );
    }

    #[test]
    fn hardware_label_avoids_hostname() {
        assert_eq!(hardware_label(None), "Windows PC, CPU");
        assert_eq!(
            hardware_label(Some("NVIDIA GeForce RTX 3060")),
            "Windows PC, NVIDIA GeForce RTX 3060"
        );
    }

    #[test]
    #[ignore = "requires local node and fake/phones.mjs on 127.0.0.1:8030"]
    fn roundtrip_against_fake_phones_server() {
        let dir = std::env::temp_dir().join(format!("ekido-bulk-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let id = Identity::create().unwrap();
        let client = BulkClient::new("http://127.0.0.1:8030".to_string(), id).unwrap();
        let joined = client.join("test-invite", "Windows PC, CPU").unwrap();
        assert!(!joined.device_id.is_empty());

        // Desktop condition (no battery fields).
        let desktop = condition_from_power_status(255, 128, 255);
        let piece = match client
            .lease(&joined.device_id, desktop.clone(), vec![], vec![])
            .unwrap()
        {
            LeaseOutcome::Piece(p) => p,
            other => panic!("expected piece, got {other:?}"),
        };
        assert_eq!(piece.rows.len(), 16);

        // Model download + SHA-256 verification via shared core.
        let model_path = ensure_verified_model(&dir, &piece.model).unwrap();
        assert!(verify_model_file(&model_path, &piece.model.sha256, piece.model.bytes).unwrap());

        // Release as paused (simulating game start / training priority).
        client
            .release_piece(
                &joined.device_id,
                &piece.piece_id,
                piece.lease,
                ReleaseReason::Paused,
            )
            .unwrap();

        // Re-lease and submit signed answers.
        let piece2 = match client
            .lease(
                &joined.device_id,
                desktop.clone(),
                vec![piece.model.sha256.clone()],
                vec![],
            )
            .unwrap()
        {
            LeaseOutcome::Piece(p) => p,
            other => panic!("expected piece on re-lease, got {other:?}"),
        };
        let answers: Vec<Answer> = piece2
            .rows
            .iter()
            .map(|r| Answer {
                index: r.index,
                text: format!("ok {}", r.index),
                tokens: 2,
            })
            .collect();
        validate_answers(&piece2.rows, piece2.max_tokens, &answers).unwrap();
        client
            .submit_result(
                &joined.device_id,
                &piece2.piece_id,
                &PieceResult {
                    lease: piece2.lease,
                    answers,
                    milliseconds: 120,
                    condition: desktop,
                },
            )
            .unwrap();

        let me = client.me(&joined.device_id).unwrap();
        assert_eq!(me.total.pieces, 1);
        assert_eq!(me.total.rows, 16);
        assert_eq!(me.total.milli_paise, 4_000);
        let _ = fs::remove_dir_all(&dir);
    }
}
