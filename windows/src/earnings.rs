//! Earnings in rupees (paise) via the provider kit's `account.ps1 earnings` command.
//! Never touches the wallet key directly. Falls back honestly when `account.ps1` isn't in the
//! installed kit yet (treat missing script as "kit update needed", not an error).

use std::fs;
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::process::powershell_path;
use crate::state::now_unix;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaidJob {
    pub job_id: String,
    pub earned_paise: u64,
    pub at: Option<String>,
    pub proof_status: Option<String>,
    pub tx_hash: Option<String>,
}

impl PaidJob {
    pub fn proof_url(&self) -> Option<String> {
        let tx = self.tx_hash.as_deref()?;
        let valid = tx.starts_with("0x")
            && tx.len() == 66
            && tx[2..].bytes().all(|b| b.is_ascii_hexdigit());
        valid.then(|| format!("https://sepolia.basescan.org/tx/{tx}"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarningsSummary {
    pub today_paise: u64,
    pub total_paise: u64,
    pub settled_jobs: u32,
    pub latest_proof_url: Option<String>,
    pub test_money: bool,
    pub kit_update_needed: bool,
    pub last_checked: Option<u64>,
    pub error: Option<String>,
    #[serde(default)]
    pub jobs: Vec<PaidJob>,
}

impl Default for EarningsSummary {
    fn default() -> Self {
        Self {
            today_paise: 0,
            total_paise: 0,
            settled_jobs: 0,
            latest_proof_url: None,
            test_money: true,
            kit_update_needed: false,
            last_checked: None,
            error: None,
            jobs: Vec::new(),
        }
    }
}

impl EarningsSummary {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, path);
            }
        }
    }

    pub fn today_label(&self) -> String {
        format_rupees(self.today_paise)
    }

    pub fn total_label(&self) -> String {
        format_rupees(self.total_paise)
    }
}

#[derive(Debug, Deserialize)]
struct KitEarningsResponse {
    #[serde(default)]
    total_paise: u64,
    #[serde(default)]
    jobs: Vec<KitJobRow>,
}

#[derive(Debug, Deserialize)]
struct KitJobRow {
    job_id: String,
    #[serde(default)]
    earned_paise: u64,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    proof: Option<KitProof>,
}

#[derive(Debug, Deserialize)]
struct KitProof {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    tx_hash: Option<String>,
}

/// Runs `account.ps1 earnings` inside the installed kit. Never reads `~/.ekido/provider.key`.
pub fn fetch_via_kit(account_script: &Path, kit_dir: &Path) -> Result<EarningsSummary, String> {
    if !account_script.is_file() {
        return Ok(EarningsSummary {
            kit_update_needed: true,
            ..EarningsSummary::default()
        });
    }
    let output = run_account_ps1(account_script, kit_dir, &["earnings".to_string()])?;
    let today = Local::now().date_naive();
    parse_account_earnings(&output, today)
}

/// Runs `account.ps1 link --user-id <id>` and returns the signed JSON body for `POST /v1/me/devices`.
/// Returns `Ok(None)` when the installed kit doesn't include `account.ps1` yet.
pub fn sign_device_link(
    account_script: &Path,
    kit_dir: &Path,
    user_id: &str,
) -> Result<Option<serde_json::Value>, String> {
    if !account_script.is_file() {
        return Ok(None);
    }
    let out = run_account_ps1(
        account_script,
        kit_dir,
        &[
            "link".to_string(),
            "--user-id".to_string(),
            user_id.trim().to_string(),
        ],
    )?;
    let value: serde_json::Value = serde_json::from_str(out.trim())
        .map_err(|_| "Could not read link signature.".to_string())?;
    Ok(Some(value))
}

fn run_account_ps1(script: &Path, kit_dir: &Path, args: &[String]) -> Result<String, String> {
    let mut cmd = Command::new(powershell_path());
    cmd.arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(script)
        .args(args)
        .current_dir(kit_dir)
        .env("PYTHONIOENCODING", "utf-8");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("Could not run account.ps1: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Could not check earnings.");
        return Err(msg.chars().take(180).collect());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with('{'))
        .ok_or_else(|| "Could not read earnings response.".to_string())?;
    Ok(line.to_string())
}

pub fn parse_account_earnings(
    json_line: &str,
    today: NaiveDate,
) -> Result<EarningsSummary, String> {
    let parsed: KitEarningsResponse = serde_json::from_str(json_line)
        .map_err(|_| "Could not read earnings response.".to_string())?;

    let mut today_paise: u64 = 0;
    let mut sum_paise: u64 = 0;
    let mut jobs = Vec::with_capacity(parsed.jobs.len());
    let mut latest_proof_url = None;

    for row in parsed.jobs {
        sum_paise = sum_paise.saturating_add(row.earned_paise);
        if is_same_local_day(row.at.as_deref(), today) {
            today_paise = today_paise.saturating_add(row.earned_paise);
        }
        let proof_status = row.proof.as_ref().and_then(|p| p.status.clone());
        let tx_hash = row.proof.as_ref().and_then(|p| p.tx_hash.clone());
        let paid = PaidJob {
            job_id: row.job_id,
            earned_paise: row.earned_paise,
            at: row.at,
            proof_status,
            tx_hash,
        };
        if latest_proof_url.is_none() {
            latest_proof_url = paid.proof_url();
        }
        jobs.push(paid);
    }

    let total_paise = if parsed.total_paise > 0 {
        parsed.total_paise
    } else {
        sum_paise
    };

    Ok(EarningsSummary {
        today_paise,
        total_paise,
        settled_jobs: jobs.len() as u32,
        latest_proof_url,
        test_money: true,
        kit_update_needed: false,
        last_checked: Some(now_unix()),
        error: None,
        jobs,
    })
}

fn is_same_local_day(iso: Option<&str>, today: NaiveDate) -> bool {
    let Some(s) = iso else {
        return false;
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return dt.with_timezone(&Local).date_naive() == today;
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc)
            .with_timezone(&Local)
            .date_naive()
            == today;
    }
    false
}

/// Formats integer paise as rupees (e.g. `8910` -> `"₹89.10"`).
pub fn format_rupees(paise: u64) -> String {
    format!("₹{}.{:02}", paise / 100, paise % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kit_earnings_in_rupees_and_validates_proof_url() {
        let tx = format!("0x{}", "ab".repeat(32));
        let raw = format!(
            r#"{{"total_paise":10910,"jobs":[{{"job_id":"j1","earned_paise":8910,"at":"2026-12-30T10:00:00+00:00","proof":{{"status":"ANCHORED","tx_hash":"{tx}"}}}},{{"job_id":"j2","earned_paise":2000,"at":"2026-12-20T10:00:00+00:00","proof":{{"status":"WAITING","tx_hash":"not-a-hash"}}}}]}}"#
        );
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let summary = parse_account_earnings(&raw, today).expect("valid earnings JSON");
        assert_eq!(summary.total_paise, 10910);
        assert_eq!(summary.today_paise, 8910);
        assert_eq!(summary.total_label(), "₹109.10");
        assert_eq!(summary.today_label(), "₹89.10");
        assert_eq!(summary.settled_jobs, 2);
        assert_eq!(
            summary.latest_proof_url.as_deref(),
            Some(format!("https://sepolia.basescan.org/tx/{tx}").as_str())
        );
        assert!(summary.jobs[1].proof_url().is_none());
    }

    #[test]
    fn formats_rupees_exactly() {
        assert_eq!(format_rupees(0), "₹0.00");
        assert_eq!(format_rupees(212), "₹2.12");
        assert_eq!(format_rupees(8910), "₹89.10");
    }

    #[test]
    fn handles_naive_utc_iso_timestamps() {
        let now_utc = Utc::now();
        let naive = now_utc.format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        let today_local = now_utc.with_timezone(&Local).date_naive();
        assert!(is_same_local_day(Some(&naive), today_local));
    }
}
