//! What only a Mac can tell: its power, its heat and its chip.

use std::process::Command;

use ekido_devices_core::messages::{Condition, ReleaseReason};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{
    NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSProcessInfoThermalState, ns_string,
};

use crate::bulk;
use crate::network::{self, Network};

/// Such as `Apple M2`. The server shows it under "My devices"; the computer's or the owner's name never leaves the Mac.
pub fn chip() -> String {
    output("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"])
        .unwrap_or_default()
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

/// Nothing else is wrong, but without a network nothing can be sent and nothing given back.
pub const OFFLINE: Blocked = ("Paused — no internet", ReleaseReason::Network);
const UNKNOWN: Blocked = ("Paused — network or power unknown", ReleaseReason::Paused);

/// A MacBook is a laptop: it works only while plugged in and not too warm (`A PC` in devices-v1.md). A desktop Mac has no battery.
pub fn condition() -> Result<Condition, Blocked> {
    let power = output("/usr/bin/pmset", &["-g", "batt"]);
    let battery = output("/usr/sbin/ioreg", &["-r", "-c", "AppleSmartBattery"]);
    // The battery says nothing about the chip, and a desktop Mac has none. macOS itself says when it has to slow down.
    let hot = NSProcessInfo::processInfo().thermalState() >= NSProcessInfoThermalState::Serious;
    read_condition(power.as_deref(), battery.as_deref(), network::now(), hot)
}

/// `None` when the program didn't start or didn't end well, which isn't the same as having nothing to say.
pub fn output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `pmset` tells the charge and whether the Mac is plugged in, `ioreg` tells the temperature.
fn read_condition(
    pmset: Option<&str>,
    ioreg: Option<&str>,
    network: Option<Network>,
    hot: bool,
) -> Result<Condition, Blocked> {
    let (Some(pmset), Some(ioreg)) = (pmset, ioreg) else {
        return Err(UNKNOWN);
    };
    let unmetered = network.map(|network| network != Network::Metered);
    // Whether there is a battery is asked apart from what it says, so a MacBook that can't read its battery never counts as a desktop.
    let battery = pmset.contains("InternalBattery")
        || (ioreg.contains("AppleSmartBattery") && !ioreg.contains("\"BatteryInstalled\" = No"));
    let percent = read_percent(pmset);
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
        None if line == 1 && !battery => 128,
        None => 255,
    };
    let mut condition =
        bulk::condition_from_power_and_network(line, flag, percent.unwrap_or(255), unmetered)?;
    if battery {
        condition.battery_temp_dc = Some(read_temperature(ioreg).ok_or((
            "Paused — battery temperature unavailable",
            ReleaseReason::Paused,
        ))?);
    }
    if hot || !condition.may_work() {
        return Err(("Paused — too warm", ReleaseReason::Warm));
    }
    if network == Some(Network::Gone) {
        return Err(OFFLINE);
    }
    Ok(condition)
}

fn read_percent(pmset: &str) -> Option<u8> {
    let line = pmset
        .lines()
        .find(|line| line.contains("InternalBattery"))?;
    let before = &line[..line.find('%')?];
    before
        .rsplit(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// The battery's `Temperature` is in tenths of a kelvin; the service takes tenths of a degree Celsius. A battery that says 0 doesn't know.
fn read_temperature(ioreg: &str) -> Option<i32> {
    let value = ioreg
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"Temperature\" = "))?;
    let celsius = value.parse::<i32>().ok()? - 2731;
    (-500..=1200).contains(&celsius).then_some(celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLUGGED: &str =
        "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged\n";
    /// A MacBook whose battery is there but doesn't say how full it is.
    const SILENT: &str = "Now drawing from 'AC Power'\n";

    /// What `ioreg` prints for a battery, as read on an M2. `VirtualTemperature` is the same warmth in hundredths of a degree Celsius.
    fn battery(kelvin: i32) -> String {
        format!(
            "+-o AppleSmartBattery  <class AppleSmartBattery, id 0x1>\n    {{\n      \"BatteryInstalled\" = Yes\n      \
             \"VirtualTemperature\" = 2639\n      \"Temperature\" = {kelvin}\n    }}\n"
        )
    }

    /// On a network that costs nothing extra, with a cool chip.
    fn read(pmset: &str, ioreg: &str) -> Result<Condition, Blocked> {
        read_condition(Some(pmset), Some(ioreg), Some(Network::Unmetered), false)
    }

    #[test]
    fn a_macbook_on_battery_may_not_work() {
        let unplugged = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t64%; discharging; 3:10 remaining\n";
        assert_eq!(
            read(unplugged, &battery(2996)).unwrap_err().1,
            ReleaseReason::Unplugged
        );
    }

    #[test]
    fn a_plugged_in_macbook_and_a_desktop_mac() {
        let laptop = read(PLUGGED, &battery(2996)).unwrap();
        assert!(laptop.charging);
        assert_eq!(
            (laptop.battery_percent, laptop.battery_temp_dc),
            (Some(100), Some(265))
        );
        for no_battery in ["", "+-o AppleSmartBattery\n \"BatteryInstalled\" = No\n"] {
            let desktop = read(SILENT, no_battery).unwrap();
            assert!(desktop.charging);
            assert_eq!(
                (desktop.battery_percent, desktop.battery_temp_dc),
                (None, None)
            );
        }
    }

    #[test]
    fn a_battery_that_says_too_little_stops_the_work() {
        let no_temperature = battery(2996).replace("\"Temperature\"", "\"Other\"");
        for silent in ["", no_temperature.as_str(), &battery(0)] {
            assert_eq!(
                read(PLUGGED, silent),
                Err((
                    "Paused — battery temperature unavailable",
                    ReleaseReason::Paused
                )),
                "the charge alone isn't enough: {silent}"
            );
        }
        assert_eq!(
            read(SILENT, &battery(2996)),
            Err(UNKNOWN),
            "a MacBook that doesn't say its charge isn't a desktop"
        );
        assert_eq!(read("", ""), Err(UNKNOWN));
        for (pmset, ioreg) in [(None, Some("")), (Some(SILENT), None)] {
            assert_eq!(
                read_condition(pmset, ioreg, Some(Network::Unmetered), false),
                Err(UNKNOWN),
                "a program that failed"
            );
        }
    }

    #[test]
    fn the_battery_stops_work_at_forty_degrees() {
        let at = |kelvin| read(PLUGGED, &battery(kelvin));
        assert_eq!(at(3130).unwrap().battery_temp_dc, Some(399));
        assert_eq!(at(3131).unwrap_err().1, ReleaseReason::Warm);
    }

    #[test]
    fn a_hotspot_no_network_and_a_hot_chip_stop_the_work() {
        let why = |network, hot| {
            read_condition(Some(PLUGGED), Some(&battery(2996)), network, hot).unwrap_err()
        };
        assert_eq!(why(Some(Network::Metered), false).1, ReleaseReason::Network);
        assert_eq!(why(Some(Network::Gone), false), OFFLINE);
        assert_eq!(
            why(Some(Network::Gone), true).1,
            ReleaseReason::Warm,
            "a lost network doesn't hide the heat"
        );
        assert_eq!(
            why(None, false).1,
            ReleaseReason::Network,
            "macOS didn't say"
        );
        assert_eq!(why(Some(Network::Unmetered), true).1, ReleaseReason::Warm);
    }

    /// Whatever this Mac is, it is read to the end: a MacBook tells both numbers, and a desktop neither.
    #[test]
    fn this_macs_own_battery_can_be_read() {
        let power = output("/usr/bin/pmset", &["-g", "batt"]).unwrap();
        let battery = output("/usr/sbin/ioreg", &["-r", "-c", "AppleSmartBattery"]).unwrap();
        println!("{power}{:?}", read_temperature(&battery));
        assert_eq!(
            read_percent(&power).is_some(),
            read_temperature(&battery).is_some()
        );
    }
}
