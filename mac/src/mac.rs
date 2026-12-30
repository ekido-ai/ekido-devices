//! The two calls that are different on a Mac.

use std::process::Command;
use std::time::Duration;

use ekido_devices_core::messages::{Condition, Join, Joined, Platform, ReleaseReason};
use ekido_devices_core::signing::{
    HEADER_DEVICE, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIME, Identity,
};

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
    let signed = identity
        .sign("POST", path, time, &body)
        .map_err(|e| e.to_string())?;
    let sent = ureq::post(&format!("{server}{path}"))
        .timeout(Duration::from_secs(30))
        .set(HEADER_DEVICE, "new")
        .set(HEADER_TIME, &signed.time.to_string())
        .set(HEADER_NONCE, &signed.nonce)
        .set(HEADER_SIGNATURE, &signed.signature)
        .set("Content-Type", "application/json")
        .send_bytes(&body);
    match sent {
        Ok(answer) => answer
            .into_json::<Joined>()
            .map(|joined| joined.device_id)
            .map_err(|e| e.to_string()),
        Err(ureq::Error::Status(status, answer)) => Err(format!(
            "The server refused the invite ({status}): {}",
            answer.into_string().unwrap_or_default()
        )),
        Err(e) => Err(format!("Could not reach the device service: {e}")),
    }
}

/// Why the Mac may not work right now, in the words and the reason `bulk.rs` uses.
pub type Blocked = (&'static str, ReleaseReason);

/// A MacBook is a laptop: it works only while plugged in and not too warm (`A PC` in devices-v1.md). A desktop Mac has no battery.
pub fn condition() -> Result<Condition, Blocked> {
    let power = output("/usr/bin/pmset", &["-g", "batt"]);
    let temperature = if power.contains("InternalBattery") {
        read_temperature(&output(
            "/usr/sbin/ioreg",
            &["-r", "-n", "AppleSmartBattery"],
        ))
    } else {
        None
    };
    read_condition(&power, temperature)
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn read_condition(pmset: &str, temperature: Option<i32>) -> Result<Condition, Blocked> {
    let percent = pmset
        .lines()
        .find(|line| line.contains("InternalBattery"))
        .and_then(|line| {
            let before = &line[..line.find('%')?];
            before
                .rsplit(|c: char| !c.is_ascii_digit())
                .next()?
                .parse::<u8>()
                .ok()
        });
    // The numbers bulk.rs takes are Windows': line 0 is on battery, 1 is plugged in; flag 128 is no battery, 255 is unknown.
    let line = if pmset.contains("'AC Power'") {
        1
    } else if pmset.contains("'Battery Power'") {
        0
    } else {
        255
    };
    let flag = match percent {
        Some(_) => 0,
        None if line == 1 => 128,
        None => 255,
    };
    // macOS has no simple answer for a metered network, so it counts as unmetered.
    let mut condition =
        bulk::condition_from_power_and_network(line, flag, percent.unwrap_or(255), Some(true))?;
    if condition.battery_percent.is_some() {
        condition.battery_temp_dc = temperature;
    }
    if !condition.may_work() {
        return Err(("Paused — too warm", ReleaseReason::Warm));
    }
    Ok(condition)
}

/// The battery's `Temperature` is in tenths of a kelvin; the service takes tenths of a degree Celsius.
fn read_temperature(ioreg: &str) -> Option<i32> {
    let value = ioreg
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"Temperature\" = "))?;
    value.parse::<i32>().ok().map(|kelvin| kelvin - 2731)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLUGGED: &str =
        "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged\n";

    #[test]
    fn a_macbook_on_battery_may_not_work() {
        let battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t64%; discharging; 3:10 remaining\n";
        assert_eq!(
            read_condition(battery, Some(300)).unwrap_err().1,
            ReleaseReason::Unplugged
        );
    }

    #[test]
    fn a_plugged_in_macbook_and_a_desktop_mac() {
        let laptop = read_condition(PLUGGED, Some(298)).unwrap();
        assert!(laptop.charging);
        assert_eq!(
            (laptop.battery_percent, laptop.battery_temp_dc),
            (Some(100), Some(298))
        );
        let desktop = read_condition("Now drawing from 'AC Power'\n", None).unwrap();
        assert!(desktop.charging);
        assert_eq!(desktop.battery_percent, None);
    }

    #[test]
    fn a_warm_macbook_and_unknown_power_may_not_work() {
        assert_eq!(
            read_condition(PLUGGED, Some(400)).unwrap_err().1,
            ReleaseReason::Warm
        );
        assert!(read_condition("", None).is_err());
    }

    #[test]
    fn the_battery_temperature_goes_from_kelvin_to_celsius() {
        // As read on an M2. `VirtualTemperature` is the same warmth in hundredths of a degree Celsius.
        let ioreg = "      \"VirtualTemperature\" = 2639\n      \"Temperature\" = 2996\n";
        assert_eq!(read_temperature(ioreg), Some(265));
        assert_eq!(read_temperature(""), None);
    }

    #[test]
    fn the_battery_stops_work_at_forty_degrees() {
        let at = |kelvin: i32| {
            read_condition(
                PLUGGED,
                read_temperature(&format!("\"Temperature\" = {kelvin}")),
            )
        };
        assert_eq!(at(3130).unwrap().battery_temp_dc, Some(399));
        assert_eq!(at(3131).unwrap_err().1, ReleaseReason::Warm);
    }
}
