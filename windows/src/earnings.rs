//! Fetches and caches test-money earnings from the coordinator's `/settlements` API.
//! A public coordinator answers that only with its operator token, which this app must never hold, so
//! there the app says it can't check instead of showing zero.
//! Uses exact integer base-unit arithmetic (6 decimals for test USDC) — never floats.

use std::fs;
use std::path::Path;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::coordinator_http_base;
use crate::state::now_unix;

const USDC_DECIMALS: u128 = 1_000_000;
const MAX_PAGES: usize = 5;
const PRIVATE_EARNINGS: &str = "This network doesn't let the app read earnings yet.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarningsSummary {
    pub today_usdc: String,
    pub total_usdc: String,
    pub settled_jobs: u32,
    pub test_money: bool,
    pub currency: String,
    pub last_checked: Option<u64>,
    pub error: Option<String>,
    /// True when the `/settlements` page cap (1,000 rows) was reached, so `total_usdc` is partial.
    #[serde(default)]
    pub partial: bool,
}

impl Default for EarningsSummary {
    fn default() -> Self {
        Self {
            today_usdc: "0.0000".to_string(),
            total_usdc: "0.0000".to_string(),
            settled_jobs: 0,
            test_money: true,
            currency: "test USDC".to_string(),
            last_checked: None,
            error: None,
            partial: false,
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
}

#[derive(Debug, Deserialize)]
struct SettlementRow {
    job_id: String,
    created_at: Option<String>,
    verdict: Option<VerdictRow>,
}

#[derive(Debug, Deserialize)]
struct VerdictRow {
    #[serde(default)]
    passed: bool,
    #[serde(default)]
    payees: Vec<String>,
    #[serde(default)]
    amounts: Vec<serde_json::Value>,
}

/// Fetches settlements from the coordinator for the given public wallet address.
pub fn fetch_earnings(
    coordinator_ws: &str,
    wallet_address: &str,
) -> Result<EarningsSummary, String> {
    let base = coordinator_http_base(coordinator_ws);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(15))
        .build();

    let mut all_rows = Vec::new();
    let mut cursor: Option<String> = None;
    let mut partial = false;

    for page_idx in 0..MAX_PAGES {
        let url = match &cursor {
            Some(job_id) => format!("{base}/settlements?limit=200&before_job_id={job_id}"),
            None => format!("{base}/settlements?limit=200"),
        };
        let resp = agent.get(&url).call().map_err(|e| match e {
            ureq::Error::Status(401 | 403, _) => PRIVATE_EARNINGS.to_string(),
            e => format!("Could not check earnings: {e}"),
        })?;
        let page: Vec<SettlementRow> = resp
            .into_json()
            .map_err(|e| format!("Could not read earnings response: {e}"))?;
        if page.len() < 200 {
            all_rows.extend(page);
            break;
        }
        if page_idx + 1 == MAX_PAGES {
            partial = true;
        }
        cursor = page.last().map(|r| r.job_id.clone());
        all_rows.extend(page);
    }

    let today = Local::now().date_naive();
    let mut summary = aggregate_settlements(&all_rows, wallet_address, today);
    summary.partial = partial;
    Ok(summary)
}

fn aggregate_settlements(
    rows: &[SettlementRow],
    wallet_address: &str,
    today: NaiveDate,
) -> EarningsSummary {
    let target = wallet_address.trim().to_ascii_lowercase();
    let mut total_base: u128 = 0;
    let mut today_base: u128 = 0;
    let mut settled_jobs: u32 = 0;

    for row in rows {
        let Some(verdict) = &row.verdict else {
            continue;
        };
        if !verdict.passed {
            continue;
        }
        let mut job_earned: u128 = 0;
        for (payee, raw_amount) in verdict.payees.iter().zip(verdict.amounts.iter()) {
            if payee.eq_ignore_ascii_case(&target) {
                job_earned = job_earned.saturating_add(parse_base_units(raw_amount));
            }
        }
        if job_earned > 0 {
            total_base = total_base.saturating_add(job_earned);
            settled_jobs = settled_jobs.saturating_add(1);
            if is_same_local_day(row.created_at.as_deref(), today) {
                today_base = today_base.saturating_add(job_earned);
            }
        }
    }

    EarningsSummary {
        today_usdc: format_usdc(today_base),
        total_usdc: format_usdc(total_base),
        settled_jobs,
        test_money: true,
        currency: "test USDC".to_string(),
        last_checked: Some(now_unix()),
        error: None,
        partial: false,
    }
}

fn parse_base_units(val: &serde_json::Value) -> u128 {
    match val {
        serde_json::Value::Number(n) => n.as_u64().map(u128::from).unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse::<u128>().unwrap_or(0),
        _ => 0,
    }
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

/// Formats 6-decimal USDC base units into a clean 4-decimal string (e.g. `2_500_000` -> `"2.5000"`).
pub fn format_usdc(base: u128) -> String {
    let whole = base / USDC_DECIMALS;
    let frac = (base % USDC_DECIMALS) / 100; // 4 decimals
    format!("{whole}.{frac:04}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_only_passed_matching_wallet_payouts() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
        let rows = vec![
            SettlementRow {
                job_id: "j1".into(),
                created_at: Some("2026-12-29T10:00:00+00:00".into()),
                verdict: Some(VerdictRow {
                    passed: true,
                    payees: vec!["0xAAA".into(), "0xBBB".into()],
                    amounts: vec![serde_json::json!(2_500_000), serde_json::json!(1_000_000)],
                }),
            },
            SettlementRow {
                job_id: "j2".into(),
                created_at: Some("2026-12-20T10:00:00+00:00".into()),
                verdict: Some(VerdictRow {
                    passed: true,
                    payees: vec!["0xaaa".into()],
                    amounts: vec![serde_json::json!("500000")],
                }),
            },
            SettlementRow {
                job_id: "j3".into(),
                created_at: Some("2026-12-29T11:00:00+00:00".into()),
                verdict: Some(VerdictRow {
                    passed: false,
                    payees: vec!["0xaaa".into()],
                    amounts: vec![serde_json::json!(9_000_000)],
                }),
            },
        ];

        let summary = aggregate_settlements(&rows, "0xAaA", today);
        assert_eq!(summary.total_usdc, "3.0000");
        assert_eq!(summary.today_usdc, "2.5000");
        assert_eq!(summary.settled_jobs, 2);
        assert!(summary.test_money);
    }

    #[test]
    fn formats_base_units_without_rounding_drift() {
        assert_eq!(format_usdc(0), "0.0000");
        assert_eq!(format_usdc(1_234_500), "1.2345");
        assert_eq!(format_usdc(12_000_000), "12.0000");
    }

    #[test]
    fn handles_naive_utc_iso_timestamps() {
        let now_utc = Utc::now();
        let naive = now_utc.format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        let today_local = now_utc.with_timezone(&Local).date_naive();
        assert!(is_same_local_day(Some(&naive), today_local));
    }
}
