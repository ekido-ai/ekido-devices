//! Bulk inference client for Ekido for Windows (`docs/api/devices-v1.md`).
//! Reuses `ekido-devices-core` for all wire types, Ed25519 signing, and model SHA-256 checks.
//! Never logs or displays the device key seed, signed download URLs, or customer row prompts.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use chrono::DateTime;
use ekido_devices_core::files;
use ekido_devices_core::messages::{
    Answer, Condition, Join, Joined, LeaseRequest, Me, Model, Piece, PieceResult, Platform,
    Release, ReleaseReason, Row,
};
use ekido_devices_core::signing::{
    HEADER_DEVICE, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIME, Identity,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::platform::dpapi;

/// Default live devices endpoint (matches `android/app/build.gradle.kts`).
pub const DEFAULT_SERVER_URL: &str = "https://api.ekido.xyz/devices";

/// Safe GPU ceiling before releasing a bulk piece as `warm`.
pub const GPU_TOO_WARM_C: u32 = 82;

/// Backoff curve after HTTP 204 ("nothing to do"): 30s -> 60s -> 120s.
pub const BACKOFF_MIN_SECS: u64 = 30;
pub const BACKOFF_MAX_SECS: u64 = 120;

/// Server cap on `LeaseRequest.models` (`server/src/api.rs:198`).
pub const MAX_ADVERTISED_MODELS: usize = 32;

/// Upper bound we honour for a server-supplied `Retry-After` header (seconds).
pub const MAX_RETRY_AFTER_SECS: u64 = 3_600;

/// Compiled-in SHA-256 of the packaged `ekido-engine.exe` in CI release builds.
const PINNED_ENGINE_SHA256: Option<&str> = option_env!("EKIDO_ENGINE_SHA256");

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const KEY_FILE: &str = "device-key.bin";
const META_FILE: &str = "device.json";
const MODELS_DIR: &str = "models";
const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_ENGINE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENGINE_STDERR_BYTES: usize = 4 * 1024;
const IO_CHUNK_BYTES: usize = 64 * 1024;
const HASH_CHUNK_BYTES: usize = 256 * 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Single expiry clock for a leased piece, combining monotonic time and wall clock so PC sleep
/// and wake cannot extend a lease beyond what the server allowed.
#[derive(Debug, Clone, Copy)]
pub struct LeaseDeadline {
    mono: Instant,
    wall: SystemTime,
}

impl LeaseDeadline {
    pub fn from_now(secs: u32) -> Self {
        let dur = Duration::from_secs(secs.into());
        Self {
            mono: Instant::now() + dur,
            wall: SystemTime::now() + dur,
        }
    }

    pub fn from_wall(wall: SystemTime) -> Self {
        let rem = wall
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO);
        Self {
            mono: Instant::now() + rem,
            wall,
        }
    }

    pub fn remaining(&self) -> Duration {
        let mono_rem = self.mono.saturating_duration_since(Instant::now());
        let wall_rem = self
            .wall
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO);
        mono_rem.min(wall_rem)
    }

    pub fn is_expired(&self) -> bool {
        self.remaining().is_zero()
    }

    pub fn expires_unix(&self) -> u64 {
        self.wall
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// Finished result held in memory and sealed on disk until accepted, rejected, or expired.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingResult {
    pub device_id: String,
    pub piece_id: String,
    pub label: String,
    pub result: PieceResult,
    pub expires_unix: u64,
}

impl PendingResult {
    pub fn deadline(&self) -> LeaseDeadline {
        LeaseDeadline::from_wall(UNIX_EPOCH + Duration::from_secs(self.expires_unix))
    }

    pub fn is_expired(&self) -> bool {
        self.deadline().is_expired()
    }
}

pub fn save_pending_result(path: &Path, pending: &PendingResult) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create data folder: {e}"))?;
    }
    let plain =
        serde_json::to_vec(pending).map_err(|e| format!("Could not encode pending result: {e}"))?;
    let sealed = dpapi::seal(&plain)
        .ok_or_else(|| "Could not protect the pending result with Windows.".to_string())?;
    let tmp = path.with_extension("bin.tmp");
    fs::write(&tmp, sealed).map_err(|e| format!("Could not write pending result: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Could not finish saving pending result: {e}"))?;
    Ok(())
}

pub fn load_pending_result(path: &Path) -> Option<PendingResult> {
    let sealed = fs::read(path).ok()?;
    let plain = dpapi::open(&sealed)?;
    let parsed: PendingResult = serde_json::from_slice(&plain).ok()?;
    if !valid_piece_id(&parsed.piece_id) || parsed.device_id.is_empty() || parsed.is_expired() {
        let _ = fs::remove_file(path);
        return None;
    }
    Some(parsed)
}

pub fn clear_pending_result(path: &Path) {
    let _ = fs::remove_file(path);
}

const MAX_SAVED_ROUNDS: usize = 24;

/// One completed, server-accepted bulk round saved locally for the speed chart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkRound {
    pub at_unix: u64,
    pub rows: u32,
    pub tokens: u32,
    pub milliseconds: u64,
}

impl BulkRound {
    pub fn tokens_per_sec(&self) -> u32 {
        if self.milliseconds == 0 {
            return 0;
        }
        ((u64::from(self.tokens) * 1_000) / self.milliseconds) as u32
    }

    pub fn formatted_time(&self) -> String {
        use chrono::{Local, TimeZone};
        Local
            .timestamp_opt(self.at_unix as i64, 0)
            .single()
            .map(|dt| dt.format("%-d %b, %-I:%M %P").to_string())
            .unwrap_or_default()
    }
}

pub fn load_rounds(path: &Path) -> Vec<BulkRound> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<BulkRound>>(&s).ok())
        .map(|mut v| {
            if v.len() > MAX_SAVED_ROUNDS {
                let drop_n = v.len() - MAX_SAVED_ROUNDS;
                v.drain(0..drop_n);
            }
            v
        })
        .unwrap_or_default()
}

pub fn record_round(path: &Path, rounds: &mut Vec<BulkRound>, round: BulkRound) {
    rounds.push(round);
    if rounds.len() > MAX_SAVED_ROUNDS {
        let drop_n = rounds.len() - MAX_SAVED_ROUNDS;
        rounds.drain(0..drop_n);
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(rounds) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

/// Current bulk worker status shown in the Earn screen.
/// Earnings stay `None` ("₹—") until a real `GET /v1/devices/me` succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BulkSnapshot {
    pub joined: bool,
    pub joining: bool,
    pub device_id: Option<String>,
    pub paused: bool,
    pub engine_ready: bool,
    pub needs_reregister: bool,
    pub status: String,
    pub active_label: Option<String>,
    pub today_milli_paise: Option<u64>,
    pub week_milli_paise: Option<u64>,
    pub total_milli_paise: Option<u64>,
    pub today_pieces: Option<u32>,
    pub total_pieces: Option<u32>,
    pub today_rows: Option<u32>,
    pub total_rows: Option<u32>,
    pub rounds: Vec<BulkRound>,
    pub error: Option<String>,
}

impl Default for BulkSnapshot {
    fn default() -> Self {
        Self {
            joined: false,
            joining: false,
            device_id: None,
            paused: false,
            engine_ready: false,
            needs_reregister: false,
            status: "Not joined yet".to_string(),
            active_label: None,
            today_milli_paise: None,
            week_milli_paise: None,
            total_milli_paise: None,
            today_pieces: None,
            total_pieces: None,
            today_rows: None,
            total_rows: None,
            rounds: Vec::new(),
            error: None,
        }
    }
}

impl BulkSnapshot {
    pub fn apply_me(&mut self, me: &Me) {
        self.device_id = Some(me.device_id.clone());
        self.joined = true;
        self.needs_reregister = false;
        self.today_milli_paise = Some(me.today.milli_paise);
        self.week_milli_paise = Some(me.week.milli_paise);
        self.total_milli_paise = Some(me.total.milli_paise);
        self.today_pieces = Some(me.today.pieces);
        self.total_pieces = Some(me.total.pieces);
        self.today_rows = Some(me.today.rows);
        self.total_rows = Some(me.total.rows);
    }

    pub fn today_label(&self) -> String {
        self.today_milli_paise
            .map(format_milli_paise)
            .unwrap_or_else(|| "₹—".to_string())
    }

    pub fn week_label(&self) -> String {
        self.week_milli_paise
            .map(format_milli_paise)
            .unwrap_or_else(|| "₹—".to_string())
    }

    pub fn total_label(&self) -> String {
        self.total_milli_paise
            .map(format_milli_paise)
            .unwrap_or_else(|| "₹—".to_string())
    }

    pub fn best_tokens_per_sec(&self) -> u32 {
        self.rounds
            .iter()
            .map(BulkRound::tokens_per_sec)
            .max()
            .unwrap_or(0)
    }
}

/// Formats thousandths of a paisa exactly without dropping fractions of a paisa:
/// - `0` -> `"₹0.00"`
/// - `250` -> `"₹0.0025"`
/// - `1250` -> `"₹0.0125"`
/// - `4000` -> `"₹0.04"`
/// - `212000` -> `"₹2.12"`
/// - `212500` -> `"₹2.125"`
pub fn format_milli_paise(milli_paise: u64) -> String {
    let paise = milli_paise / 1_000;
    let rem = milli_paise % 1_000;
    let base = format!("₹{}.{:02}", paise / 100, paise % 100);
    if rem == 0 {
        base
    } else {
        let frac = format!("{rem:03}");
        let trimmed = frac.trim_end_matches('0');
        format!("{base}{trimmed}")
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

/// Picks the configured bulk server URL (`EKIDO_DEVICES_URL` override in debug, or live default).
pub fn server_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(custom) = std::env::var("EKIDO_DEVICES_URL")
        && let Ok(clean) = validate_server_url(&custom)
    {
        return clean;
    }
    DEFAULT_SERVER_URL.to_string()
}

/// Strict URL parser accepting only `https://`, or loopback `http://127.0.0.1` / `localhost` / `[::1]`.
/// Rejects userinfo (`@`), whitespace, control characters, empty hosts, and invalid ports.
fn parse_and_validate_url(raw: &str, allow_query: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2_048
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("Server or download address is not valid.".to_string());
    }
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "Address must start with https://.".to_string())?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return Err("Address must use https:// (or localhost for testing).".to_string());
    }
    if rest.contains('#') {
        return Err("Address must not contain a fragment.".to_string());
    }

    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    if !allow_query && tail.contains('?') {
        return Err("Bulk server address must not contain a query string.".to_string());
    }
    if authority.is_empty() || authority.contains('@') {
        return Err("Address authority is not valid.".to_string());
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (ipv6, after_close) = after_open
            .split_once(']')
            .ok_or_else(|| "IPv6 address is missing a closing bracket.".to_string())?;
        let port = if after_close.is_empty() {
            None
        } else {
            let p = after_close
                .strip_prefix(':')
                .ok_or_else(|| "Invalid port separator.".to_string())?;
            Some(parse_port(p)?)
        };
        (ipv6, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(parse_port(p)?))
    } else {
        (authority, None)
    };
    let _ = port;

    let is_ipv6 = authority.starts_with('[');
    if host.is_empty() || (!is_ipv6 && host.contains(':')) || host.contains('\\') {
        return Err("Address host is not valid.".to_string());
    }
    let host_ok = if is_ipv6 {
        host.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        host.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    if !host_ok {
        return Err("Address host contains invalid characters.".to_string());
    }

    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback())
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());

    if scheme.eq_ignore_ascii_case("http") && !is_loopback {
        return Err(
            "Bulk server address must use https:// (or localhost for testing).".to_string(),
        );
    }

    let out = if allow_query {
        trimmed.to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    };
    Ok(out)
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port: u16 = raw
        .parse()
        .map_err(|_| "Address port is not valid.".to_string())?;
    if port == 0 {
        return Err("Address port must be between 1 and 65535.".to_string());
    }
    Ok(port)
}

/// Accepts only `https://`, or loopback `http://127.0.0.1` / `localhost` / `[::1]` for `fake/phones.mjs`.
pub fn validate_server_url(raw: &str) -> Result<String, String> {
    let cleaned = parse_and_validate_url(raw, false)?;
    if cleaned.len() > 256 {
        return Err("Bulk server address is too long.".to_string());
    }
    Ok(cleaned)
}

/// Validates a model download URL (HTTPS with optional presigned query, or loopback for local tests).
pub fn validate_model_url(raw: &str) -> Result<(), String> {
    parse_and_validate_url(raw, true).map(|_| ())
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

/// Loads the existing Ed25519 identity sealed with Windows DPAPI.
/// NEVER replaces an unreadable or undecryptable key — fails closed so the device ID is not orphaned.
pub fn load_identity(data_dir: &Path) -> Result<Identity, String> {
    let key_path = data_dir.join(KEY_FILE);
    let sealed = fs::read(&key_path).map_err(|_| {
        "Saved bulk key could not be unlocked. Register again to get a new device ID.".to_string()
    })?;
    let plain = dpapi::open(&sealed).ok_or_else(|| {
        "Saved bulk key could not be unlocked. Register again to get a new device ID.".to_string()
    })?;
    let seed = <[u8; 32]>::try_from(plain.as_slice()).map_err(|_| {
        "Saved bulk key could not be unlocked. Register again to get a new device ID.".to_string()
    })?;
    Ok(Identity::from_seed(&seed))
}

/// Creates and DPAPI-seals a brand-new Ed25519 identity without overwriting an existing key file.
/// Only call for a new registration.
pub fn create_new_identity(data_dir: &Path) -> Result<Identity, String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("Could not create data folder: {e}"))?;
    let key_path = data_dir.join(KEY_FILE);
    if key_path.exists() {
        return Err(
            "A saved bulk key already exists. Register again to get a new device ID.".to_string(),
        );
    }
    let id = Identity::create().map_err(|e| format!("Could not create device key: {e}"))?;
    let sealed = dpapi::seal(&id.seed())
        .ok_or_else(|| "Could not protect the device key with Windows.".to_string())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&key_path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "A saved bulk key already exists. Register again to get a new device ID."
                    .to_string()
            } else {
                format!("Could not save device key: {e}")
            }
        })?;
    if let Err(e) = file.write_all(&sealed).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&key_path);
        return Err(format!("Could not save device key: {e}"));
    }
    Ok(id)
}

/// True when a registration file exists on disk (even if it cannot be parsed).
pub fn has_registration(data_dir: &Path) -> bool {
    data_dir.join(META_FILE).exists()
}

/// Holds the single-join lock until dropped, so two joins can never run at the same time.
pub struct JoinGuard<'a> {
    flag: &'a AtomicBool,
}

impl Drop for JoinGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

pub fn try_begin_join(flag: &AtomicBool) -> Result<JoinGuard<'_>, String> {
    flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| JoinGuard { flag })
        .map_err(|_| "Already joining. Please wait.".to_string())
}

/// Removes saved bulk registration files when the user explicitly chooses "Register again".
pub fn reset_registration(data_dir: &Path) {
    let _ = fs::remove_file(data_dir.join(META_FILE));
    let _ = fs::remove_file(data_dir.join(KEY_FILE));
    let _ = fs::remove_file(data_dir.join("bulk-linked"));
    let _ = fs::remove_file(data_dir.join("pending-result.bin"));
}

/// Signs the account-link payload using the bulk device's own Ed25519 key (matches `Platform.kt:59-62`).
pub fn sign_account_link(
    data_dir: &Path,
    user_id: &str,
    clock_offset_secs: i64,
) -> Result<serde_json::Value, String> {
    let meta =
        DeviceMeta::load(data_dir).ok_or_else(|| "Bulk device is not joined yet.".to_string())?;
    let identity = load_identity(data_dir)?;
    let local = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let time = local.saturating_add(clock_offset_secs);
    let signed = identity
        .sign("POST", "/v1/me/devices", time, user_id.as_bytes())
        .map_err(|e| format!("Could not sign account link: {e}"))?;
    Ok(serde_json::json!({
        "device_id": meta.device_id,
        "time": signed.time,
        "nonce": signed.nonce,
        "signature": signed.signature,
    }))
}

/// Builds a generic hardware label without hostname or user name.
pub fn hardware_label(gpu_name: Option<&str>) -> String {
    match gpu_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(gpu) => format!("Windows PC, {gpu}"),
        None => "Windows PC, CPU".to_string(),
    }
}

/// Reads the Windows metered-network state via WinRT `NetworkInformation`.
/// Returns `Some(true)` only when the internet connection is explicitly unrestricted (not metered,
/// not roaming, not approaching data limit), `Some(false)` when metered/restricted, and `None`
/// when unknown (which pauses bulk work).
pub fn probe_unmetered_network() -> Option<bool> {
    #[cfg(windows)]
    {
        let script = r#"
$ErrorActionPreference = 'Stop'
[Windows.Networking.Connectivity.NetworkInformation, Windows.Networking.Connectivity, ContentType = WindowsRuntime] | Out-Null
$profile = [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile()
if ($null -eq $profile) { Write-Output 'UNKNOWN'; exit 0 }
$cost = $profile.GetConnectionCost()
if ($null -eq $cost) { Write-Output 'UNKNOWN'; exit 0 }
if ($cost.Roaming -or $cost.ApproachingDataLimit -or $cost.OverDataLimit) { Write-Output 'METERED'; exit 0 }
switch ($cost.NetworkCostType.ToString()) {
  'Unrestricted' { Write-Output 'UNMETERED' }
  'Fixed' { Write-Output 'METERED' }
  'Variable' { Write-Output 'METERED' }
  default { Write-Output 'UNKNOWN' }
}
"#;
        let mut cmd = Command::new(crate::process::powershell_path());
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let job = crate::process::JobObject::new()?;
        let mut child = cmd.spawn().ok()?;
        if !job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let stdout = child.stdout.take();
        let reader = stdout.map(|s| {
            thread::spawn(move || {
                let mut buf = String::new();
                let _ = s.take(256).read_to_string(&mut buf);
                buf
            })
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if started.elapsed() < Duration::from_secs(10) => {
                    thread::sleep(Duration::from_millis(100));
                }
                _ => {
                    job.terminate();
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        }?;
        let text = reader.and_then(|h| h.join().ok()).unwrap_or_default();
        if !status.success() {
            return None;
        }
        parse_network_cost(&text)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn parse_network_cost(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "UNMETERED" => Some(true),
        "METERED" => Some(false),
        _ => None,
    }
}

/// Converts a Windows `BatteryTemperature` reading (tenths of a degree Kelvin) to tenths of a
/// degree Celsius, rounding 0.05 °C up so 313.1 K (39.95 °C) pauses at 40.0 °C.
/// Rejects zero and out-of-range values (< -50.0 °C or > 120.0 °C).
pub fn kelvin_tenths_to_celsius_tenths(raw: u32) -> Option<i32> {
    if !(2231..=3931).contains(&raw) {
        return None;
    }
    Some(raw as i32 - 2731)
}

/// Reads the battery's own temperature via `IOCTL_BATTERY_QUERY_INFORMATION` (`BatteryTemperature`).
/// We do not use `MSAcpi_ThermalZoneTemperature` because that reports board/CPU thermal zones,
/// not the battery. Returns the warmest readable battery in tenths of a degree Celsius, or `None`
/// if any present battery does not expose a valid temperature reading (many Windows laptop battery
/// drivers return `ERROR_INVALID_FUNCTION` for `BatteryTemperature`, which pauses bulk work).
pub fn probe_battery_temp_dc() -> Option<i32> {
    #[cfg(windows)]
    {
        use std::mem::size_of;
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
            DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, GUID_DEVCLASS_BATTERY, HDEVINFO,
            SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
            SetupDiGetDeviceInterfaceDetailW,
        };
        use windows_sys::Win32::Foundation::{
            CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;
        use windows_sys::Win32::System::Power::{
            BATTERY_QUERY_INFORMATION, BatteryTemperature, IOCTL_BATTERY_QUERY_INFORMATION,
            IOCTL_BATTERY_QUERY_TAG,
        };

        struct DevInfoGuard(HDEVINFO);
        impl Drop for DevInfoGuard {
            fn drop(&mut self) {
                unsafe {
                    SetupDiDestroyDeviceInfoList(self.0);
                }
            }
        }

        struct HandleGuard(HANDLE);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }

        let raw_info = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVCLASS_BATTERY,
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if raw_info == INVALID_HANDLE_VALUE as HDEVINFO {
            return None;
        }
        let info = DevInfoGuard(raw_info);

        let mut warmest: Option<i32> = None;
        let mut index = 0u32;
        loop {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                InterfaceClassGuid: GUID_DEVCLASS_BATTERY,
                Flags: 0,
                Reserved: 0,
            };
            let ok = unsafe {
                SetupDiEnumDeviceInterfaces(
                    info.0,
                    std::ptr::null(),
                    &GUID_DEVCLASS_BATTERY,
                    index,
                    &mut iface,
                )
            };
            if ok == 0 {
                break;
            }
            index += 1;

            let mut required = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    info.0,
                    &iface,
                    std::ptr::null_mut(),
                    0,
                    &mut required,
                    std::ptr::null_mut(),
                );
            }
            let min_size = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if required < min_size {
                return None;
            }

            let mut buf = vec![0u64; (required as usize).div_ceil(size_of::<u64>())];
            let detail_ptr = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            unsafe {
                (*detail_ptr).cbSize = min_size;
            }
            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    info.0,
                    &iface,
                    detail_ptr,
                    required,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }

            let path_ptr = unsafe { std::ptr::addr_of!((*detail_ptr).DevicePath).cast::<u16>() };
            let header_bytes = unsafe { path_ptr.cast::<u8>().offset_from(buf.as_ptr().cast()) };
            if header_bytes < 0 || header_bytes as usize >= required as usize {
                return None;
            }
            let max_u16 = (required as usize - header_bytes as usize) / size_of::<u16>();
            let path_slice = unsafe { std::slice::from_raw_parts(path_ptr, max_u16) };
            let nul = path_slice.iter().position(|&c| c == 0)?;
            let wide_path = &path_slice[..=nul];

            let handle = unsafe {
                CreateFileW(
                    wide_path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let handle = HandleGuard(handle);

            let wait = 0u32;
            let mut tag = 0u32;
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle.0,
                    IOCTL_BATTERY_QUERY_TAG,
                    (&wait as *const u32).cast(),
                    size_of::<u32>() as u32,
                    (&mut tag as *mut u32).cast(),
                    size_of::<u32>() as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            if tag == 0 {
                continue;
            }

            let query = BATTERY_QUERY_INFORMATION {
                BatteryTag: tag,
                InformationLevel: BatteryTemperature,
                AtRate: 0,
            };
            let mut temp_k_tenths = 0u32;
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    handle.0,
                    IOCTL_BATTERY_QUERY_INFORMATION,
                    (&query as *const BATTERY_QUERY_INFORMATION).cast(),
                    size_of::<BATTERY_QUERY_INFORMATION>() as u32,
                    (&mut temp_k_tenths as *mut u32).cast(),
                    size_of::<u32>() as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || (returned as usize) < size_of::<u32>() {
                return None;
            }
            let temp_dc = kelvin_tenths_to_celsius_tenths(temp_k_tenths)?;
            warmest = Some(warmest.map_or(temp_dc, |cur| cur.max(temp_dc)));
        }

        warmest
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Builds a `Condition` from live Windows power status, battery temperature, and network cost.
/// Returns `Err(reason_label, ReleaseReason)` if power, battery temperature, or network state is
/// unknown or disallows work.
pub fn current_condition(
    unmetered: Option<bool>,
) -> Result<Condition, (&'static str, ReleaseReason)> {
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
        if ok == 0 {
            return Err(("Paused — network or power unknown", ReleaseReason::Paused));
        }
        let needs_battery_temp = unmetered == Some(true)
            && status.BatteryFlag != 255
            && (status.BatteryFlag & 128) == 0
            && status.ACLineStatus == 1
            && status.BatteryLifePercent != 255;
        let battery_temp_dc = if needs_battery_temp {
            probe_battery_temp_dc()
        } else {
            None
        };
        condition_from_power_and_network(
            status.ACLineStatus,
            status.BatteryFlag,
            status.BatteryLifePercent,
            battery_temp_dc,
            unmetered,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = unmetered;
        Err(("Paused — network or power unknown", ReleaseReason::Paused))
    }
}

/// Pure conversion from Win32 `SYSTEM_POWER_STATUS`, battery temperature, and network cost for
/// unit testing. `battery_flag == 255` means UNKNOWN (not "no battery"); only bit 7 with
/// `flag != 255` means the PC has no battery (desktop). On any machine with a battery, a missing
/// temperature or a temperature >= 40.0 °C (400 tenths) pauses work.
pub fn condition_from_power_and_network(
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    battery_temp_dc: Option<i32>,
    unmetered: Option<bool>,
) -> Result<Condition, (&'static str, ReleaseReason)> {
    let Some(is_unmetered) = unmetered else {
        return Err(("Paused — network or power unknown", ReleaseReason::Network));
    };
    if !is_unmetered {
        return Err(("Paused — metered network", ReleaseReason::Network));
    }
    if battery_flag == 255 {
        return Err(("Paused — network or power unknown", ReleaseReason::Paused));
    }
    let no_battery = (battery_flag & 128) != 0;
    if no_battery {
        return Ok(Condition {
            charging: true,
            unmetered: true,
            battery_percent: None,
            battery_temp_dc: None,
        });
    }
    let charging = match ac_line_status {
        1 => true,
        0 => return Err(("Paused — unplugged", ReleaseReason::Unplugged)),
        _ => return Err(("Paused — network or power unknown", ReleaseReason::Paused)),
    };
    if battery_life_percent == 255 {
        return Err(("Paused — network or power unknown", ReleaseReason::Paused));
    }
    let Some(temp_dc) = battery_temp_dc else {
        return Err((
            "Paused — battery temperature unavailable",
            ReleaseReason::Paused,
        ));
    };
    if temp_dc >= Condition::TOO_WARM_DC {
        return Err(("Paused — battery warm", ReleaseReason::Warm));
    }
    Ok(Condition {
        charging,
        unmetered: true,
        battery_percent: Some(battery_life_percent.min(100)),
        battery_temp_dc: Some(temp_dc),
    })
}

/// Locates `ekido-engine.exe` next to this executable.
/// `EKIDO_ENGINE_BIN` is debug-only; release builds require the compiled-in SHA-256 pin to match.
pub fn find_engine_binary() -> Result<Option<PathBuf>, String> {
    #[cfg(debug_assertions)]
    if let Ok(override_path) = std::env::var("EKIDO_ENGINE_BIN") {
        let p = PathBuf::from(override_path);
        if p.is_file() {
            return Ok(Some(p));
        }
    }
    let Some(exe) = std::env::current_exe().ok() else {
        return Ok(None);
    };
    let Some(dir) = exe.parent() else {
        return Ok(None);
    };
    let beside = dir.join("ekido-engine.exe");
    if !beside.is_file() {
        return Ok(None);
    }
    verify_engine_integrity(&beside)?;
    Ok(Some(beside))
}

fn verify_engine_integrity(path: &Path) -> Result<(), String> {
    let expected = match PINNED_ENGINE_SHA256 {
        Some(hash) if valid_sha256_hex(hash) => hash,
        #[cfg(not(debug_assertions))]
        _ => return Err("Bulk engine integrity hash is missing from this build.".to_string()),
        #[cfg(debug_assertions)]
        _ => return Ok(()),
    };
    let file = File::open(path).map_err(|e| format!("Could not open bulk engine: {e}"))?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK_BYTES];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Could not check bulk engine: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = files::hex(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("Bulk engine failed integrity check and was not started.".to_string());
    }
    Ok(())
}

/// Returns up to 32 SHA-256 names of `.gguf` files stored in `%LOCALAPPDATA%\Ekido\models`,
/// ordered most recently modified first.
pub fn list_cached_models(data_dir: &Path) -> Vec<String> {
    let dir = data_dir.join(MODELS_DIR);
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(SystemTime, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("gguf") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && valid_sha256_hex(stem)
        {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            items.push((mtime, stem.to_string()));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    items.truncate(MAX_ADVERTISED_MODELS);
    items.into_iter().map(|(_, sha)| sha).collect()
}

/// Downloads (if needed) and strictly verifies a model file in chunks, respecting `deadline`
/// and `should_stop` so games, pause, training, or GPU heat interrupt immediately.
/// Never leaks signed URLs or query parameters in errors.
pub fn ensure_verified_model(
    data_dir: &Path,
    model: &Model,
    deadline: &LeaseDeadline,
    mut should_stop: impl FnMut() -> Option<ReleaseReason>,
) -> Result<PathBuf, EngineAbort> {
    if !valid_sha256_hex(&model.sha256) {
        return Err(EngineAbort::Failed(
            "Server sent an invalid model hash.".to_string(),
        ));
    }
    if model.bytes == 0 || model.bytes > MAX_DOWNLOAD_BYTES {
        return Err(EngineAbort::Failed(
            "Server sent an invalid model size.".to_string(),
        ));
    }
    validate_model_url(&model.url).map_err(EngineAbort::Failed)?;
    if let Some(reason) = should_stop() {
        return Err(EngineAbort::Released(reason));
    }
    if deadline.is_expired() {
        return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
    }

    let models_dir = data_dir.join(MODELS_DIR);
    fs::create_dir_all(&models_dir)
        .map_err(|e| EngineAbort::Failed(format!("Could not create models folder: {e}")))?;
    let target = models_dir.join(format!("{}.gguf", model.sha256));

    if target.is_file() {
        match verify_model_file_interruptible(
            &target,
            &model.sha256,
            model.bytes,
            deadline,
            &mut should_stop,
        ) {
            Ok(true) => return Ok(target),
            Ok(false) => {
                let _ = fs::remove_file(&target);
            }
            Err(abort) => return Err(abort),
        }
    }

    let part = models_dir.join(format!("{}.gguf.part", model.sha256));
    let _ = fs::remove_file(&part);

    let read_timeout = deadline
        .remaining()
        .clamp(Duration::from_secs(1), Duration::from_secs(30));
    let connect_timeout = deadline
        .remaining()
        .clamp(Duration::from_secs(1), Duration::from_secs(15));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(connect_timeout)
        .timeout_read(read_timeout)
        .build();
    let resp = agent
        .get(&model.url)
        .call()
        .map_err(|e| EngineAbort::Failed(sanitize_download_error(&e)))?;

    let mut reader = resp.into_reader().take(model.bytes + 1);
    let mut out = File::create(&part)
        .map_err(|e| EngineAbort::Failed(format!("Could not write model file: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; IO_CHUNK_BYTES];
    let mut total: u64 = 0;

    loop {
        if let Some(reason) = should_stop() {
            drop(out);
            let _ = fs::remove_file(&part);
            return Err(EngineAbort::Released(reason));
        }
        if deadline.is_expired() {
            drop(out);
            let _ = fs::remove_file(&part);
            return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
        }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(_) => {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(EngineAbort::Failed(
                    "Could not finish downloading model (network error).".to_string(),
                ));
            }
        };
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > model.bytes {
            drop(out);
            let _ = fs::remove_file(&part);
            return Err(EngineAbort::Failed(
                "Downloaded model exceeded the expected size and was deleted.".to_string(),
            ));
        }
        if let Err(e) = out.write_all(&buf[..n]) {
            drop(out);
            let _ = fs::remove_file(&part);
            return Err(EngineAbort::Failed(format!(
                "Could not write model file: {e}"
            )));
        }
        hasher.update(&buf[..n]);
    }
    drop(out);

    let digest = files::hex(&hasher.finalize());
    if total != model.bytes || !digest.eq_ignore_ascii_case(&model.sha256) {
        let _ = fs::remove_file(&part);
        return Err(EngineAbort::Failed(
            "Downloaded model failed SHA-256 verification and was deleted.".to_string(),
        ));
    }

    fs::rename(&part, &target).map_err(|e| {
        let _ = fs::remove_file(&part);
        EngineAbort::Failed(format!("Could not save verified model: {e}"))
    })?;
    Ok(target)
}

/// Never lets a presigned download URL or query string leak into logs or the window.
pub fn sanitize_download_error(err: &ureq::Error) -> String {
    match err {
        ureq::Error::Status(status, _) => format!("Could not download model (HTTP {status})."),
        ureq::Error::Transport(_) => "Could not download model (network error).".to_string(),
    }
}

#[cfg(test)]
pub fn verify_model_file(path: &Path, sha256: &str, bytes: u64) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| format!("Could not open model file: {e}"))?;
    files::matches(std::io::BufReader::new(file), sha256, bytes)
        .map_err(|e| format!("Could not verify model file: {e}"))
}

fn verify_model_file_interruptible(
    path: &Path,
    sha256: &str,
    bytes: u64,
    deadline: &LeaseDeadline,
    should_stop: &mut impl FnMut() -> Option<ReleaseReason>,
) -> Result<bool, EngineAbort> {
    let file = File::open(path)
        .map_err(|e| EngineAbort::Failed(format!("Could not open model file: {e}")))?;
    let meta = file
        .metadata()
        .map_err(|e| EngineAbort::Failed(format!("Could not read model info: {e}")))?;
    if meta.len() != bytes {
        return Ok(false);
    }
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        if let Some(reason) = should_stop() {
            return Err(EngineAbort::Released(reason));
        }
        if deadline.is_expired() {
            return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| EngineAbort::Failed(format!("Could not verify model file: {e}")))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        hasher.update(&buf[..n]);
    }
    Ok(total == bytes && files::hex(&hasher.finalize()).eq_ignore_ascii_case(sha256))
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

#[derive(Debug)]
pub enum SubmitOutcome {
    Accepted,
    Expired,
    Rejected(String),
    RetryAfter(u64),
    Retryable(String),
}

#[derive(Debug)]
pub enum ReleaseOutcome {
    Done,
    RetryAfter(u64),
    Failed(String),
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

    pub fn clock_offset_secs(&self) -> i64 {
        self.clock_offset_secs.load(Ordering::Relaxed)
    }

    fn now_secs(&self) -> i64 {
        let local = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        local.saturating_add(self.clock_offset_secs.load(Ordering::Relaxed))
    }

    fn update_clock(&self, date_header: Option<&str>) -> bool {
        let Some(raw) = date_header else {
            return false;
        };
        if let Ok(dt) = DateTime::parse_from_rfc2822(raw) {
            let local = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let offset = dt.timestamp().saturating_sub(local);
            self.clock_offset_secs.store(offset, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn signed_request_with(
        &self,
        agent: &ureq::Agent,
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
        let req = agent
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

    /// Sends a signed request; on HTTP 401 with a `Date` header, learns the server clock and retries once.
    fn send_with_clock_retry(
        &self,
        method: &str,
        path: &str,
        device_header: &str,
        body: &[u8],
    ) -> Result<Result<ureq::Response, (u16, ureq::Response)>, ()> {
        self.send_with_clock_retry_using(&self.agent, method, path, device_header, body)
    }

    fn send_with_clock_retry_using(
        &self,
        agent: &ureq::Agent,
        method: &str,
        path: &str,
        device_header: &str,
        body: &[u8],
    ) -> Result<Result<ureq::Response, (u16, ureq::Response)>, ()> {
        for attempt in 0..2 {
            let req = match self.signed_request_with(agent, method, path, device_header, body) {
                Ok(r) => r,
                Err(_) => break,
            };
            let result = if body.is_empty() {
                req.call()
            } else {
                req.send_bytes(body)
            };
            match result {
                Ok(resp) => {
                    self.update_clock(resp.header("Date"));
                    return Ok(Ok(resp));
                }
                Err(ureq::Error::Status(401, resp)) if attempt == 0 => {
                    let learned = self.update_clock(resp.header("Date"));
                    if !learned {
                        return Ok(Err((401, resp)));
                    }
                    // Retry once with the newly learned server clock offset.
                    continue;
                }
                Err(ureq::Error::Status(status, resp)) => {
                    self.update_clock(resp.header("Date"));
                    return Ok(Err((status, resp)));
                }
                Err(ureq::Error::Transport(_)) => return Err(()),
            }
        }
        let req = self
            .signed_request_with(agent, method, path, device_header, body)
            .expect("signing failed");
        match if body.is_empty() {
            req.call()
        } else {
            req.send_bytes(body)
        } {
            Ok(resp) => Ok(Ok(resp)),
            Err(ureq::Error::Status(status, resp)) => Ok(Err((status, resp))),
            Err(ureq::Error::Transport(_)) => Err(()),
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
        match self.send_with_clock_retry("POST", path, "new", &body) {
            Ok(Ok(resp)) => resp
                .into_json::<Joined>()
                .map_err(|e| format!("Could not read join response: {e}")),
            Ok(Err((status, resp))) => Err(friendly_status_error(status, resp)),
            Err(_) => Err("Could not reach bulk server.".to_string()),
        }
    }

    pub fn me(&self, device_id: &str) -> Result<Me, String> {
        let path = "/v1/devices/me";
        match self.send_with_clock_retry("GET", path, device_id, &[]) {
            Ok(Ok(resp)) => resp
                .into_json::<Me>()
                .map_err(|e| format!("Could not read bulk earnings: {e}")),
            Ok(Err((status, resp))) => Err(friendly_status_error(status, resp)),
            Err(_) => Err("Could not reach bulk server.".to_string()),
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
        let mut capped_models = models;
        capped_models.truncate(MAX_ADVERTISED_MODELS);
        let body = serde_json::to_vec(&LeaseRequest {
            condition,
            models: capped_models,
            held,
        })
        .map_err(|e| format!("Could not encode lease request: {e}"))?;
        match self.send_with_clock_retry("POST", path, device_id, &body) {
            Ok(Ok(resp)) => {
                if resp.status() == 204 {
                    return Ok(LeaseOutcome::Empty);
                }
                let piece = resp
                    .into_json::<Piece>()
                    .map_err(|e| format!("Could not read work piece: {e}"))?;
                Ok(LeaseOutcome::Piece(piece))
            }
            Ok(Err((429, resp))) => Ok(LeaseOutcome::RetryAfter(parse_retry_after(&resp))),
            Ok(Err((409, resp))) => Ok(LeaseOutcome::NotAllowed(friendly_status_error(409, resp))),
            Ok(Err((status, resp))) => Err(friendly_status_error(status, resp)),
            Err(_) => Err("Could not reach bulk server.".to_string()),
        }
    }

    #[cfg(test)]
    pub fn submit_result(
        &self,
        device_id: &str,
        piece_id: &str,
        result: &PieceResult,
    ) -> SubmitOutcome {
        self.submit_result_within(device_id, piece_id, result, Duration::from_secs(45))
    }

    pub fn submit_result_within(
        &self,
        device_id: &str,
        piece_id: &str,
        result: &PieceResult,
        max_wait: Duration,
    ) -> SubmitOutcome {
        if max_wait.is_zero() {
            return SubmitOutcome::Expired;
        }
        if !valid_piece_id(piece_id) {
            return SubmitOutcome::Rejected("Invalid piece id.".to_string());
        }
        let path = format!("/v1/work/{piece_id}/result");
        let body = match serde_json::to_vec(result) {
            Ok(b) => b,
            Err(e) => {
                return SubmitOutcome::Rejected(format!("Could not encode piece result: {e}"));
            }
        };
        let timeout = max_wait.clamp(Duration::from_secs(1), Duration::from_secs(45));
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(timeout.min(Duration::from_secs(15)))
            .timeout_read(timeout)
            .timeout_write(timeout)
            .build();
        match self.send_with_clock_retry_using(&agent, "POST", &path, device_id, &body) {
            Ok(Ok(resp)) => {
                let text = resp.into_string().unwrap_or_default();
                if result_is_accepted(&text) {
                    SubmitOutcome::Accepted
                } else {
                    SubmitOutcome::Rejected(
                        "Server returned an unexpected result response.".to_string(),
                    )
                }
            }
            Ok(Err((429, resp))) => SubmitOutcome::RetryAfter(parse_retry_after(&resp)),
            Ok(Err((409, _))) => SubmitOutcome::Expired,
            Ok(Err((422, resp))) => SubmitOutcome::Rejected(friendly_status_error(422, resp)),
            Ok(Err((status, resp))) => {
                let msg = friendly_status_error(status, resp);
                if status >= 500 {
                    SubmitOutcome::Retryable(msg)
                } else {
                    SubmitOutcome::Rejected(msg)
                }
            }
            Err(_) => SubmitOutcome::Retryable("Could not send bulk result.".to_string()),
        }
    }

    pub fn release_piece(
        &self,
        device_id: &str,
        piece_id: &str,
        lease: u32,
        reason: ReleaseReason,
    ) -> ReleaseOutcome {
        self.release_piece_using(&self.agent, device_id, piece_id, lease, reason)
    }

    fn release_piece_using(
        &self,
        agent: &ureq::Agent,
        device_id: &str,
        piece_id: &str,
        lease: u32,
        reason: ReleaseReason,
    ) -> ReleaseOutcome {
        if !valid_piece_id(piece_id) {
            return ReleaseOutcome::Failed("Invalid piece id.".to_string());
        }
        let path = format!("/v1/work/{piece_id}/release");
        let body = match serde_json::to_vec(&Release { lease, reason }) {
            Ok(b) => b,
            Err(e) => {
                return ReleaseOutcome::Failed(format!("Could not encode release request: {e}"));
            }
        };
        match self.send_with_clock_retry_using(agent, "POST", &path, device_id, &body) {
            Ok(Ok(_resp)) => ReleaseOutcome::Done,
            Ok(Err((409, _))) => ReleaseOutcome::Done,
            Ok(Err((429, resp))) => ReleaseOutcome::RetryAfter(parse_retry_after(&resp)),
            Ok(Err((status, resp))) => ReleaseOutcome::Failed(friendly_status_error(status, resp)),
            Err(_) => ReleaseOutcome::Failed("Could not reach bulk server.".to_string()),
        }
    }

    pub fn release_piece_quick(
        &self,
        device_id: &str,
        piece_id: &str,
        lease: u32,
        reason: ReleaseReason,
    ) -> ReleaseOutcome {
        let quick = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout_read(Duration::from_secs(3))
            .timeout_write(Duration::from_secs(3))
            .build();
        self.release_piece_using(&quick, device_id, piece_id, lease, reason)
    }
}

/// Server returns `{"accepted": true}` when a bulk result is recorded.
pub fn result_is_accepted(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("accepted").and_then(serde_json::Value::as_bool))
        == Some(true)
}

pub fn parse_retry_after(resp: &ureq::Response) -> u64 {
    parse_retry_after_header(resp.header("Retry-After"))
}

pub fn parse_retry_after_header(header: Option<&str>) -> u64 {
    header
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(BACKOFF_MIN_SECS)
        .clamp(1, MAX_RETRY_AFTER_SECS)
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

/// Checks every answer matches `server/src/store.rs:605-618`:
/// exact count, exact order, `tokens <= max_tokens`, `text.len() <= 64 * max_tokens`, and no `\0`.
pub fn validate_answers(rows: &[Row], max_tokens: u32, answers: &[Answer]) -> Result<(), String> {
    if answers.len() != rows.len() {
        return Err(format!(
            "Engine returned {} answers for {} rows.",
            answers.len(),
            rows.len()
        ));
    }
    let max_bytes = 64usize.saturating_mul(max_tokens as usize);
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
        if answer.text.len() > max_bytes {
            return Err(format!(
                "Answer text exceeded max length ({} > {max_bytes} bytes).",
                answer.text.len()
            ));
        }
        if answer.text.contains('\0') {
            return Err("Answer text contained an invalid NUL byte.".to_string());
        }
    }
    Ok(())
}

/// Active bulk engine handle so `MENU_QUIT` can terminate the engine Job Object immediately.
#[derive(Clone, Default)]
pub struct ActiveEngine {
    #[cfg(windows)]
    job: Arc<std::sync::Mutex<Option<Arc<crate::process::JobObject>>>>,
}

impl ActiveEngine {
    #[cfg(windows)]
    fn set(&self, job: Arc<crate::process::JobObject>) {
        let mut slot = self.job.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(job);
    }

    #[cfg(windows)]
    fn clear(&self) {
        let mut slot = self.job.lock().unwrap_or_else(|e| e.into_inner());
        *slot = None;
    }

    pub fn terminate(&self) {
        #[cfg(windows)]
        {
            let mut slot = self.job.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = slot.take() {
                job.terminate();
            }
        }
    }
}

/// Runs the local `ekido-engine.exe` inside a Windows Job Object, draining stdout/stderr
/// concurrently so large answers can never deadlock the pipe.
pub fn run_engine(
    engine_bin: &Path,
    model_path: &Path,
    piece: &Piece,
    deadline: &LeaseDeadline,
    active_engine: &ActiveEngine,
    mut should_stop: impl FnMut() -> Option<ReleaseReason>,
) -> Result<(Vec<Answer>, u64), EngineAbort> {
    if deadline.is_expired() {
        return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
    }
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

    // Create the Job Object before spawning so no crash can orphan `ekido-engine.exe`.
    #[cfg(windows)]
    let job =
        Arc::new(crate::process::JobObject::new().ok_or_else(|| {
            EngineAbort::Failed("Could not create Windows Job Object.".to_string())
        })?);

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| EngineAbort::Failed(format!("Could not start bulk engine: {e}")))?;

    #[cfg(windows)]
    {
        if !job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EngineAbort::Failed(
                "Could not take control of the bulk engine.".to_string(),
            ));
        }
        active_engine.set(Arc::clone(&job));
    }

    let too_large = Arc::new(AtomicBool::new(false));
    let stdout_handle = child.stdout.take().map(|stdout| {
        let too_large = Arc::clone(&too_large);
        thread::spawn(move || {
            let mut out = Vec::new();
            let mut reader = stdout.take((MAX_ENGINE_OUTPUT_BYTES + 1) as u64);
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if out.len() + n > MAX_ENGINE_OUTPUT_BYTES {
                            too_large.store(true, Ordering::Relaxed);
                            break;
                        }
                        out.extend_from_slice(&buf[..n]);
                    }
                    Err(_) => break,
                }
            }
            out
        })
    });
    let stderr_handle = child.stderr.take().map(|stderr| {
        thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr
                .take(MAX_ENGINE_STDERR_BYTES as u64)
                .read_to_string(&mut buf);
            buf
        })
    });

    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{payload}");
    }

    let terminate_child = |child: &mut std::process::Child| {
        #[cfg(windows)]
        job.terminate();
        let _ = child.kill();
        let _ = child.wait();
        #[cfg(windows)]
        active_engine.clear();
    };

    let status = loop {
        if let Some(reason) = should_stop() {
            terminate_child(&mut child);
            let _ = stdout_handle.map(|h| h.join());
            let _ = stderr_handle.map(|h| h.join());
            return Err(EngineAbort::Released(reason));
        }
        if too_large.load(Ordering::Relaxed) {
            terminate_child(&mut child);
            let _ = stdout_handle.map(|h| h.join());
            let _ = stderr_handle.map(|h| h.join());
            return Err(EngineAbort::Failed(
                "Engine output exceeded size limit.".to_string(),
            ));
        }
        if deadline.is_expired() {
            terminate_child(&mut child);
            let _ = stdout_handle.map(|h| h.join());
            let _ = stderr_handle.map(|h| h.join());
            return Err(EngineAbort::Failed("Piece deadline reached.".to_string()));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                terminate_child(&mut child);
                let _ = stdout_handle.map(|h| h.join());
                let _ = stderr_handle.map(|h| h.join());
                return Err(EngineAbort::Failed(format!("Engine check failed: {e}")));
            }
        }
    };

    #[cfg(windows)]
    active_engine.clear();
    let _ = active_engine;

    let raw_out = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let raw_err = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let msg = raw_err.trim();
        return Err(EngineAbort::Failed(if msg.is_empty() {
            format!("Engine stopped ({status}).")
        } else {
            msg.chars().take(240).collect()
        }));
    }
    if too_large.load(Ordering::Relaxed) {
        return Err(EngineAbort::Failed(
            "Engine output exceeded size limit.".to_string(),
        ));
    }

    let line = String::from_utf8_lossy(&raw_out);
    let parsed: EngineResponse = serde_json::from_str(line.trim())
        .map_err(|e| EngineAbort::Failed(format!("Engine returned invalid JSON: {e}")))?;
    validate_answers(&piece.rows, piece.max_tokens, &parsed.answers)
        .map_err(EngineAbort::Failed)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok((parsed.answers, elapsed_ms))
}

#[derive(Debug)]
pub enum EngineAbort {
    Released(ReleaseReason),
    Failed(String),
}

/// Joins this PC with an invite code and persists non-secret metadata on success.
/// Refuses while a registration file exists, so a missing key can never trigger a new key until
/// the person explicitly resets.
pub fn join_device(
    data_dir: &Path,
    invite: &str,
    gpu_name: Option<&str>,
) -> Result<(DeviceMeta, Option<Me>, Arc<BulkClient>), String> {
    if has_registration(data_dir) {
        return Err(
            "This PC already has a bulk registration. Register again to get a new device ID."
                .to_string(),
        );
    }
    let key_path = data_dir.join(KEY_FILE);
    let identity = if key_path.is_file() {
        load_identity(data_dir)?
    } else {
        create_new_identity(data_dir)?
    };
    let url = server_url();
    let client = Arc::new(BulkClient::new(url.clone(), identity)?);
    let joined = client.join(invite, &hardware_label(gpu_name))?;
    let meta = DeviceMeta {
        device_id: joined.device_id,
        server_url: url,
    };
    meta.save(data_dir)?;
    let me = client.me(&meta.device_id).ok();
    Ok((meta, me, client))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekido_devices_core::signing::verify;

    #[test]
    fn desktop_condition_omits_battery_fields() {
        let desktop = condition_from_power_and_network(255, 128, 255, None, Some(true)).unwrap();
        assert!(desktop.may_work());
        assert!(!desktop.has_battery_readings());
        assert_eq!(
            serde_json::to_string(&desktop).unwrap(),
            r#"{"charging":true,"unmetered":true}"#
        );
    }

    #[test]
    fn unknown_power_or_network_pauses_bulk_work() {
        // battery_flag == 255 means unknown, NOT desktop no-battery!
        assert!(condition_from_power_and_network(1, 255, 255, Some(300), Some(true)).is_err());
        assert!(condition_from_power_and_network(255, 128, 255, None, None).is_err());
        assert!(condition_from_power_and_network(255, 128, 255, None, Some(false)).is_err());
        assert!(condition_from_power_and_network(255, 1, 60, Some(300), Some(true)).is_err());
        assert!(condition_from_power_and_network(1, 1, 255, Some(300), Some(true)).is_err());
    }

    #[test]
    fn laptop_condition_stops_when_unplugged() {
        let unplugged = condition_from_power_and_network(0, 1, 55, Some(320), Some(true));
        assert_eq!(
            unplugged,
            Err(("Paused — unplugged", ReleaseReason::Unplugged))
        );

        let plugged = condition_from_power_and_network(1, 9, 82, Some(320), Some(true)).unwrap();
        assert!(plugged.may_work());
        assert_eq!(plugged.battery_percent, Some(82));
        assert_eq!(plugged.battery_temp_dc, Some(320));
    }

    #[test]
    fn laptop_temperature_rule_pauses_missing_or_at_40c() {
        assert_eq!(
            condition_from_power_and_network(1, 9, 82, None, Some(true)),
            Err((
                "Paused — battery temperature unavailable",
                ReleaseReason::Paused
            ))
        );
        assert_eq!(
            condition_from_power_and_network(1, 9, 82, Some(400), Some(true)),
            Err(("Paused — battery warm", ReleaseReason::Warm))
        );
        let cool = condition_from_power_and_network(1, 9, 82, Some(399), Some(true)).unwrap();
        assert!(cool.may_work());
        assert_eq!(cool.battery_temp_dc, Some(399));

        let desktop = condition_from_power_and_network(255, 128, 255, None, Some(true)).unwrap();
        assert!(desktop.may_work());
        assert_eq!(desktop.battery_temp_dc, None);
    }

    #[test]
    fn kelvin_tenths_conversion_rounds_conservatively() {
        assert_eq!(kelvin_tenths_to_celsius_tenths(2996), Some(265));
        assert_eq!(kelvin_tenths_to_celsius_tenths(3130), Some(399));
        assert_eq!(kelvin_tenths_to_celsius_tenths(3131), Some(400));
        assert_eq!(kelvin_tenths_to_celsius_tenths(0), None);
        assert_eq!(kelvin_tenths_to_celsius_tenths(1000), None);
        assert_eq!(kelvin_tenths_to_celsius_tenths(5000), None);
    }

    #[test]
    fn second_join_is_refused_while_one_is_running_or_registered() {
        let flag = AtomicBool::new(false);
        let first = try_begin_join(&flag).unwrap();
        assert!(try_begin_join(&flag).is_err());
        drop(first);
        assert!(try_begin_join(&flag).is_ok());

        let dir = std::env::temp_dir().join(format!("ekido-join-exists-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(META_FILE),
            r#"{"device_id":"old-id","server_url":"https://api.ekido.xyz/devices"}"#,
        )
        .unwrap();
        assert!(join_device(&dir, "invite-code", None).is_err());
        assert!(!dir.join(KEY_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_new_identity_does_not_overwrite_existing_key() {
        let dir = std::env::temp_dir().join(format!("ekido-no-overwrite-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key_path = dir.join(KEY_FILE);
        fs::write(&key_path, b"existing-key-bytes").unwrap();
        assert!(create_new_identity(&dir).is_err());
        assert_eq!(fs::read(&key_path).unwrap(), b"existing-key-bytes");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_milli_paise_exactly() {
        assert_eq!(format_milli_paise(0), "₹0.00");
        assert_eq!(format_milli_paise(250), "₹0.0025");
        assert_eq!(format_milli_paise(1_250), "₹0.0125");
        assert_eq!(format_milli_paise(4_000), "₹0.04");
        assert_eq!(format_milli_paise(212_000), "₹2.12");
        assert_eq!(format_milli_paise(212_500), "₹2.125");
        assert_eq!(format_milli_paise(212_999), "₹2.12999");
    }

    #[test]
    fn rejects_bad_urls_hashes_and_piece_ids() {
        assert!(validate_server_url("https://api.ekido.xyz/devices").is_ok());
        assert!(validate_server_url("http://127.0.0.1:8030").is_ok());
        assert!(validate_server_url("http://localhost:8030").is_ok());
        assert!(validate_server_url("http://[::1]:8030").is_ok());
        assert!(validate_server_url("http://example.com").is_err());
        assert!(validate_server_url("http://127.0.0.1.evil.com/").is_err());
        assert!(validate_server_url("https://user:pass@api.ekido.xyz/devices").is_err());
        assert!(validate_server_url("https://api.ekido.xyz/devices?x=1").is_err());
        assert!(validate_server_url("https://api.ekido.xyz:99999/devices").is_err());
        assert!(validate_server_url("https://api.ekido.xyz/devices bad").is_err());
        assert!(validate_model_url("https://r2.example.com/m.gguf?X-Amz-Signature=abc").is_ok());
        assert!(validate_model_url("http://r2.example.com/m.gguf").is_err());
        assert!(valid_piece_id("11111111-2222-3333-4444-555555555555"));
        assert!(!valid_piece_id("../me"));
        assert!(!valid_sha256_hex("not-a-hash"));
        assert!(valid_sha256_hex(&"a".repeat(64)));
    }

    #[test]
    fn backoff_and_retry_after_bounds() {
        assert_eq!(next_backoff_secs(0), 30);
        assert_eq!(next_backoff_secs(30), 60);
        assert_eq!(next_backoff_secs(60), 120);
        assert_eq!(next_backoff_secs(120), 120);
        assert_eq!(parse_retry_after_header(Some("300")), 300);
        assert_eq!(
            parse_retry_after_header(Some("99999")),
            MAX_RETRY_AFTER_SECS
        );
        assert_eq!(parse_retry_after_header(None), BACKOFF_MIN_SECS);
    }

    #[test]
    fn validates_answers_including_length_and_nul() {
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
        let with_nul = vec![
            Answer {
                index: 0,
                text: "bad\0text".into(),
                tokens: 2,
            },
            good[1].clone(),
        ];
        assert!(validate_answers(&rows, 16, &with_nul).is_err());
        let too_many_bytes = vec![
            Answer {
                index: 0,
                text: "a".repeat(64 * 16 + 1),
                tokens: 2,
            },
            good[1].clone(),
        ];
        assert!(validate_answers(&rows, 16, &too_many_bytes).is_err());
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
    fn caps_advertised_models_at_32() {
        let dir = std::env::temp_dir().join(format!("ekido-models-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let models = dir.join(MODELS_DIR);
        fs::create_dir_all(&models).unwrap();
        for i in 0..40 {
            let name = format!("{i:064x}.gguf");
            fs::write(models.join(name), b"x").unwrap();
        }
        let listed = list_cached_models(&dir);
        assert_eq!(listed.len(), 32);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_key_is_never_silently_replaced() {
        let dir = std::env::temp_dir().join(format!("ekido-corrupt-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key_path = dir.join(KEY_FILE);
        fs::write(&key_path, b"corrupt-bytes").unwrap();
        assert!(load_identity(&dir).is_err());
        assert_eq!(fs::read(&key_path).unwrap(), b"corrupt-bytes");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_download_error_hides_signed_url() {
        let err = ureq::Error::Status(
            403,
            ureq::Response::new(403, "Forbidden", "denied").unwrap(),
        );
        let msg = sanitize_download_error(&err);
        assert_eq!(msg, "Could not download model (HTTP 403).");
        assert!(!msg.contains("Signature"));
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

        let desktop = condition_from_power_and_network(255, 128, 255, None, Some(true)).unwrap();
        let piece = match client
            .lease(&joined.device_id, desktop.clone(), vec![], vec![])
            .unwrap()
        {
            LeaseOutcome::Piece(p) => p,
            other => panic!("expected piece, got {other:?}"),
        };
        assert_eq!(piece.rows.len(), 16);

        let deadline = LeaseDeadline::from_now(piece.deadline_seconds);
        let model_path = ensure_verified_model(&dir, &piece.model, &deadline, || None).unwrap();
        assert!(verify_model_file(&model_path, &piece.model.sha256, piece.model.bytes).unwrap());

        assert!(matches!(
            client.release_piece(
                &joined.device_id,
                &piece.piece_id,
                piece.lease,
                ReleaseReason::Paused,
            ),
            ReleaseOutcome::Done
        ));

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
        assert!(matches!(
            client.submit_result(
                &joined.device_id,
                &piece2.piece_id,
                &PieceResult {
                    lease: piece2.lease,
                    answers,
                    milliseconds: 120,
                    condition: desktop,
                },
            ),
            SubmitOutcome::Accepted
        ));

        let me = client.me(&joined.device_id).unwrap();
        assert_eq!(me.total.pieces, 1);
        assert_eq!(me.total.rows, 16);
        assert_eq!(me.total.milli_paise, 4_000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn result_requires_accepted_true() {
        assert!(result_is_accepted(r#"{"accepted":true}"#));
        assert!(result_is_accepted(r#"{"accepted": true, "extra": 1}"#));
        assert!(!result_is_accepted(r#"{"accepted":false}"#));
        assert!(!result_is_accepted(r#"{}"#));
        assert!(!result_is_accepted("ok"));
        assert!(!result_is_accepted(""));
    }

    #[test]
    fn round_history_persists_caps_and_computes_speed() {
        let dir = std::env::temp_dir().join(format!("ekido-rounds-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("rounds.json");
        let mut rounds = Vec::new();
        for i in 0..30u64 {
            record_round(
                &file,
                &mut rounds,
                BulkRound {
                    at_unix: 1_767_170_000 + i,
                    rows: 16,
                    tokens: 320,
                    milliseconds: 10_000,
                },
            );
        }
        assert_eq!(rounds.len(), MAX_SAVED_ROUNDS);
        assert_eq!(rounds[0].tokens_per_sec(), 32);
        let reloaded = load_rounds(&file);
        assert_eq!(reloaded.len(), MAX_SAVED_ROUNDS);
        let mut snap = BulkSnapshot {
            rounds: reloaded,
            week_milli_paise: Some(212_000),
            ..BulkSnapshot::default()
        };
        assert_eq!(snap.week_label(), "₹2.12");
        assert_eq!(snap.best_tokens_per_sec(), 32);
        snap.rounds.push(BulkRound {
            at_unix: 1_767_170_100,
            rows: 16,
            tokens: 400,
            milliseconds: 10_000,
        });
        assert_eq!(snap.best_tokens_per_sec(), 40);
        let _ = fs::remove_dir_all(&dir);
    }
}
