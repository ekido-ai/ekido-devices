//! What only a Mac can tell: its power, its heat and its chip.

use std::process::Command;

use ekido_devices_core::messages::{Condition, ReleaseReason};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{
    NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSProcessInfoThermalState, ns_string,
};

use crate::{bulk, network};

/// Such as `Apple M2`. The server shows it under "My devices"; the computer's or the owner's name never leaves the Mac.
pub fn chip() -> String {
    output("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"])
        .trim()
        .to_string()
}

/// While this is held, the Mac doesn't fall asleep, and macOS doesn't slow the app down because its window is closed.
pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

pub fn stay_awake() -> Awake {
    Awake(
        NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiated,
            ns_string!("Answering a piece of a bulk run"),
        ),
    )
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the activity came from `beginActivityWithOptions_reason`.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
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
    // The battery says nothing about the chip, and a desktop Mac has none. macOS itself says when it has to slow down.
    let hot = NSProcessInfo::processInfo().thermalState() >= NSProcessInfoThermalState::Serious;
    read_condition(&power, temperature, network::unmetered(), hot)
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn read_condition(
    pmset: &str,
    temperature: Option<i32>,
    unmetered: Option<bool>,
    hot: bool,
) -> Result<Condition, Blocked> {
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
    let mut condition =
        bulk::condition_from_power_and_network(line, flag, percent.unwrap_or(255), unmetered)?;
    if condition.battery_percent.is_some() {
        condition.battery_temp_dc = temperature;
    }
    if hot || !condition.may_work() {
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

    /// On a network that costs nothing extra, with a cool chip.
    fn read(pmset: &str, temperature: Option<i32>) -> Result<Condition, Blocked> {
        read_condition(pmset, temperature, Some(true), false)
    }

    #[test]
    fn a_macbook_on_battery_may_not_work() {
        let battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t64%; discharging; 3:10 remaining\n";
        assert_eq!(
            read(battery, Some(300)).unwrap_err().1,
            ReleaseReason::Unplugged
        );
    }

    #[test]
    fn a_plugged_in_macbook_and_a_desktop_mac() {
        let laptop = read(PLUGGED, Some(298)).unwrap();
        assert!(laptop.charging);
        assert_eq!(
            (laptop.battery_percent, laptop.battery_temp_dc),
            (Some(100), Some(298))
        );
        let desktop = read("Now drawing from 'AC Power'\n", None).unwrap();
        assert!(desktop.charging);
        assert_eq!(desktop.battery_percent, None);
    }

    #[test]
    fn a_warm_macbook_and_unknown_power_may_not_work() {
        assert_eq!(read(PLUGGED, Some(400)).unwrap_err().1, ReleaseReason::Warm);
        assert!(read("", None).is_err());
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
            read(
                PLUGGED,
                read_temperature(&format!("\"Temperature\" = {kelvin}")),
            )
        };
        assert_eq!(at(3130).unwrap().battery_temp_dc, Some(399));
        assert_eq!(at(3131).unwrap_err().1, ReleaseReason::Warm);
    }

    #[test]
    fn a_hotspot_and_a_hot_chip_stop_the_work() {
        let why = |unmetered, hot| {
            read_condition(PLUGGED, Some(298), unmetered, hot)
                .unwrap_err()
                .1
        };
        assert_eq!(why(Some(false), false), ReleaseReason::Network);
        assert_eq!(why(None, false), ReleaseReason::Network, "macOS didn't say");
        assert_eq!(why(Some(true), true), ReleaseReason::Warm);
    }
}
