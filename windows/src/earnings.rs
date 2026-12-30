//! Earnings in rupees (paise) via the provider kit's `account.ps1 earnings` command.
//! Never touches the wallet key directly. Falls back honestly when `account.ps1` isn't in the
//! installed kit yet (treat missing script as "kit update needed", not an error).

use std::fs;
use std::path::Path;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::state::now_unix;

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
    pub today_paise: Option<u64>,
    pub total_paise: Option<u64>,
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
            today_paise: None,
            total_paise: None,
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
        self.today_paise
            .map(format_rupees)
            .unwrap_or_else(|| "₹—".to_string())
    }

    pub fn total_label(&self) -> String {
        self.total_paise
            .map(format_rupees)
            .unwrap_or_else(|| "₹—".to_string())
    }
}

#[derive(Debug, Deserialize)]
struct KitEarningsResponse {
    #[serde(default)]
    total_paise: Option<u64>,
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
    let output = run_account_ps1(
        account_script,
        kit_dir,
        &["earnings".to_string()],
        "Could not check earnings right now.",
    )?;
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
        "Could not link this PC right now.",
    )?;
    let value: serde_json::Value = serde_json::from_str(out.trim())
        .map_err(|_| "Could not read link signature.".to_string())?;
    Ok(Some(value))
}

fn run_account_ps1(
    script: &Path,
    kit_dir: &Path,
    args: &[String],
    safe_error: &'static str,
) -> Result<String, String> {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let capture = Arc::clone(&lines);
    let mut handle = crate::process::spawn_ps1(script, kit_dir, args, move |line| {
        let mut g = capture.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() < 200 {
            g.push(line.to_string());
        }
    })
    .map_err(|_| safe_error.to_string())?;

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = handle.try_wait() {
            break status;
        }
        if Instant::now() >= deadline {
            handle.stop_tree();
            return Err("Timed out while talking to the provider kit.".to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Err(safe_error.to_string());
    }
    let line = lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .rev()
        .map(|l| l.trim())
        .find(|l| l.starts_with('{'))
        .map(str::to_string)
        .ok_or_else(|| "Could not read earnings response.".to_string())?;
    Ok(line)
}

pub fn parse_account_earnings(
    json_line: &str,
    today: NaiveDate,
) -> Result<EarningsSummary, String> {
    let parsed: KitEarningsResponse = serde_json::from_str(json_line)
        .map_err(|_| "Could not read earnings response.".to_string())?;

    let mut today_paise: u64 = 0;
    let mut all_dates_valid = true;
    let mut jobs = Vec::with_capacity(parsed.jobs.len());
    let mut latest_proof_url = None;

    for row in parsed.jobs {
        if let Some(is_today) = same_local_day(row.at.as_deref(), today) {
            if is_today {
                today_paise = today_paise.saturating_add(row.earned_paise);
            }
        } else {
            all_dates_valid = false;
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

    // Never invent a missing server total or overwrite a real 0 by summing partial job lists.
    Ok(EarningsSummary {
        today_paise: all_dates_valid.then_some(today_paise),
        total_paise: parsed.total_paise,
        settled_jobs: jobs.len() as u32,
        latest_proof_url,
        test_money: true,
        kit_update_needed: false,
        last_checked: Some(now_unix()),
        error: None,
        jobs,
    })
}

fn same_local_day(iso: Option<&str>, today: NaiveDate) -> Option<bool> {
    let s = iso?;
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Local).date_naive() == today);
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(
            DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc)
                .with_timezone(&Local)
                .date_naive()
                == today,
        );
    }
    None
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
        assert_eq!(summary.total_paise, Some(10910));
        assert_eq!(summary.today_paise, Some(8910));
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
    fn keeps_missing_or_zero_server_total_honest() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let missing = parse_account_earnings(
            r#"{"jobs":[{"job_id":"j1","earned_paise":500,"at":"2026-12-30T10:00:00+00:00"}]}"#,
            today,
        )
        .unwrap();
        assert_eq!(missing.total_paise, None);
        assert_eq!(missing.total_label(), "₹—");

        let zero = parse_account_earnings(
            r#"{"total_paise":0,"jobs":[{"job_id":"j1","earned_paise":500,"at":"2026-12-30T10:00:00+00:00"}]}"#,
            today,
        )
        .unwrap();
        assert_eq!(zero.total_paise, Some(0));
        assert_eq!(zero.total_label(), "₹0.00");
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
        assert_eq!(same_local_day(Some(&naive), today_local), Some(true));
        assert_eq!(same_local_day(None, today_local), None);
    }
}
