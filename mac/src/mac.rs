//! The two calls that are different on a Mac.

use std::process::Command;
use std::time::Duration;

use ekido_devices_core::messages::{Condition, Join, Joined, Platform};
use ekido_devices_core::signing::{HEADER_DEVICE, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIME, Identity};

use crate::bulk;

/// Joins as a Mac. `BulkClient::join` names Windows, so this one call is made here.
pub fn join(server: &str, identity: &Identity, invite: &str) -> Result<String, String> {
    let server = bulk::validate_server_url(server)?;
    let body = serde_json::to_vec(&Join {
        invite: invite.trim().to_string(),
        public_key: identity.public_key(),
        platform: Platform::Mac,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        hardware: "Mac".to_string(), // never the computer's or the owner's name
    })
    .map_err(|e| e.to_string())?;
    let path = "/v1/devices/join";
    let time = chrono::Utc::now().timestamp();
    let signed = identity.sign("POST", path, time, &body).map_err(|e| e.to_string())?;
    let sent = ureq::post(&format!("{server}{path}"))
        .timeout(Duration::from_secs(30))
        .set(HEADER_DEVICE, "new")
        .set(HEADER_TIME, &signed.time.to_string())
        .set(HEADER_NONCE, &signed.nonce)
        .set(HEADER_SIGNATURE, &signed.signature)
        .set("Content-Type", "application/json")
        .send_bytes(&body);
    match sent {
        Ok(answer) => answer.into_json::<Joined>().map(|joined| joined.device_id).map_err(|e| e.to_string()),
        Err(ureq::Error::Status(status, answer)) => Err(format!("The server refused the invite ({status}): {}", answer.into_string().unwrap_or_default())),
        Err(e) => Err(format!("Could not reach the device service: {e}")),
    }
}

/// A MacBook is a laptop: it says when it is unplugged and how full it is (`A PC` in devices-v1.md). A desktop Mac has no battery.
pub fn condition() -> Condition {
    let mut condition = read_condition(&output("/usr/bin/pmset", &["-g", "batt"]));
    if condition.battery_percent.is_some() {
        condition.battery_temp_dc = read_temperature(&output("/usr/sbin/ioreg", &["-r", "-n", "AppleSmartBattery"]));
    }
    condition
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// The battery's `Temperature` is in hundredths of a degree; the service takes tenths.
fn read_temperature(ioreg: &str) -> Option<i32> {
    let value = ioreg.lines().find_map(|line| line.trim().strip_prefix("\"Temperature\" = "))?;
    value.parse::<i32>().ok().map(|hundredths| hundredths / 10)
}

fn read_condition(pmset: &str) -> Condition {
    let percent = pmset.lines().find(|line| line.contains("InternalBattery")).and_then(|line| {
        let before = &line[..line.find('%')?];
        before.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse::<u8>().ok()
    });
    // The numbers bulk.rs takes are Windows': 0 is on battery, 1 is plugged in, flag 128 is no battery.
    let plugged = u8::from(!pmset.contains("'Battery Power'"));
    match percent {
        Some(percent) => bulk::condition_from_power_status(plugged, 0, percent),
        None => bulk::condition_from_power_status(plugged, 128, 255),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macbook_on_battery_is_not_charging() {
        let condition = read_condition("Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t64%; discharging; 3:10 remaining\n");
        assert!(!condition.charging);
        assert_eq!(condition.battery_percent, Some(64));
    }

    #[test]
    fn the_battery_temperature_is_in_tenths_of_a_degree() {
        let ioreg = "      \"VirtualTemperature\" = 2509\n      \"Temperature\" = 2983\n";
        assert_eq!(read_temperature(ioreg), Some(298));
        assert_eq!(read_temperature(""), None);
    }

    #[test]
    fn a_plugged_in_macbook_and_a_desktop_mac() {
        let laptop = read_condition("Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged\n");
        assert!(laptop.charging);
        assert_eq!(laptop.battery_percent, Some(100));
        let desktop = read_condition("Now drawing from 'AC Power'\n");
        assert!(desktop.charging);
        assert_eq!(desktop.battery_percent, None);
    }
}
