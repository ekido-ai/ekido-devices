//! Whether the owner needs this Mac's power for something else, such as a game, a video export or an Xcode build. They come first, like games
//! on a PC (`A PC` in devices-v1.md).

use std::collections::HashMap;
use std::ffi::c_int;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// More than this share of the graphics chip's time for other programs is too much. On an M2, a browser and an editor took 0.14 together, and a
/// program as heavy as a game 0.72, or 0.36 to 0.44 when it had to share the chip with our engine.
const GPU: f64 = 0.3;
/// The same for the time of all cores: up to 0.41 while working on something or in a small Xcode build, up to 0.82 in a full Rust build, and 0.98
/// for a video export.
const CPU: f64 = 0.6;
/// The shares are taken over at least this long, or half of it after a break.
const LOOK: Duration = Duration::from_secs(4);
/// An older look says nothing about now.
const OLD: Duration = Duration::from_secs(20);
/// An export or a build has calm moments. The work goes on after this long without a busy one.
const CALM: Duration = Duration::from_secs(30);
/// What this app itself runs. The last one is Apple's: before the engine's first piece on a Mac it fits the engine to the chip, which takes all
/// cores for some seconds.
const OURS: [&str; 3] = ["ekido-mac", "ekido-engine", "MTLCompilerService"];
/// Draws every window and the desktop. A moving desktop picture and a few windows were enough for 0.33, and a game leaves it only 0.06.
const SCREEN: &str = "WindowServer";

/// What was used up to one moment.
struct Look {
    at: Instant,
    /// Nanoseconds on the graphics chip, by program.
    gpu: HashMap<String, u64>,
    cpu: Cores,
    /// Ticks that this app's own processes took of `cpu`.
    own: HashMap<u32, u64>,
}

/// Ticks of all cores together. Each is a hundredth of a second of one core.
#[derive(Clone, Copy)]
struct Cores {
    busy: u32,
    idle: u32,
}

#[derive(Default)]
struct Seen {
    last: Option<Look>,
    /// Whether it was too much between the last two looks.
    much: bool,
    busy_at: Option<Instant>,
}

impl Seen {
    /// Too much once can be an app that opens. Twice in a row is work.
    fn add(&mut self, now: Look) {
        let much = self.last.as_ref().is_some_and(|last| too_much(last, &now));
        if much && self.much {
            self.busy_at = Some(now.at);
        }
        self.much = much;
        self.last = Some(now);
    }
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// Asked before each piece and every two seconds during one. After a break the answer takes a moment, because one look says nothing.
pub fn busy() -> bool {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_default();
    match seen.last.as_ref().map(|last| last.at.elapsed()) {
        Some(age) if age < LOOK => {}
        Some(age) if age < OLD => seen.add(look()),
        _ => {
            seen.last = None;
            seen.add(look());
            for _ in 0..2 {
                std::thread::sleep(LOOK / 2);
                seen.add(look());
                if !seen.much {
                    break;
                }
            }
        }
    }
    seen.busy_at.is_some_and(|at| at.elapsed() < CALM)
}

fn too_much(before: &Look, now: &Look) -> bool {
    let (gpu, cpu) = shares(before, now);
    gpu > GPU || cpu > CPU
}

/// What other programs used of the graphics chip and of all cores between two looks, each from 0 to 1.
fn shares(before: &Look, now: &Look) -> (f64, f64) {
    let used: u64 = now
        .gpu
        .iter()
        .map(|(program, used)| used.saturating_sub(before.gpu.get(program).copied().unwrap_or(0)))
        .sum();
    let time = now.at.duration_since(before.at).as_nanos().max(1);
    let own: u64 = now
        .own
        .iter()
        .map(|(process, used)| used.saturating_sub(before.own.get(process).copied().unwrap_or(0)))
        .sum();
    let busy = f64::from(now.cpu.busy.wrapping_sub(before.cpu.busy));
    let idle = f64::from(now.cpu.idle.wrapping_sub(before.cpu.idle));
    (
        used as f64 / time as f64,
        (busy - own as f64).max(0.0) / (busy + idle).max(1.0),
    )
}

fn look() -> Look {
    let ioreg = crate::mac::output(
        "/usr/sbin/ioreg",
        &["-r", "-c", "AGXDeviceUserClient", "-w0"],
    );
    let ps = crate::mac::output("/bin/ps", &["-Axo", "pid=,time=,comm="]);
    Look {
        at: Instant::now(),
        gpu: read_gpu(&ioreg.unwrap_or_default()),
        cpu: read_cores(),
        own: read_own(&ps.unwrap_or_default()),
    }
}

/// macOS keeps, for each program that uses the graphics chip, how long the chip worked for it. A program can have several entries.
fn read_gpu(ioreg: &str) -> HashMap<String, u64> {
    let mut used = HashMap::new();
    for entry in ioreg.split("+-o ") {
        // Such as "pid 616, ControlCenter".
        let Some(program) = entry
            .split_once("\"IOUserClientCreator\" = \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(program, _)| program)
        else {
            continue;
        };
        if program.ends_with(SCREEN) || OURS.iter().any(|ours| program.ends_with(ours)) {
            continue;
        }
        let time: u64 = entry
            .split("\"accumulatedGPUTime\"=")
            .skip(1)
            .filter_map(|rest| {
                let digits = rest.find(|c: char| !c.is_ascii_digit())?;
                rest[..digits].parse::<u64>().ok()
            })
            .sum();
        *used.entry(program.to_string()).or_insert(0) += time;
    }
    used
}

/// How long each of this app's processes has used the cores so far.
fn read_own(ps: &str) -> HashMap<u32, u64> {
    ps.lines()
        .filter_map(|line| {
            // Such as "  512   1:02.50 /Applications/Ekido.app/Contents/MacOS/ekido-mac": minutes, seconds and hundredths.
            let (process, rest) = line.trim_start().split_once(' ')?;
            let (time, program) = rest.trim_start().split_once(' ')?;
            if !OURS.contains(&program.rsplit('/').next()?) {
                return None;
            }
            let mut numbers = time.split([':', '.', ',']).map(str::parse::<u64>);
            let mut next = || numbers.next()?.ok();
            let (minutes, seconds, hundredths) = (next()?, next()?, next()?);
            Some((
                process.parse().ok()?,
                (minutes * 60 + seconds) * 100 + hundredths,
            ))
        })
        .collect()
}

unsafe extern "C" {
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, what: c_int, answer: *mut u32, count: *mut u32) -> c_int;
}

/// The ticks count up from the Mac's start and begin again at 0 when they don't fit any more.
fn read_cores() -> Cores {
    const HOST_CPU_LOAD_INFO: c_int = 3;
    // Asked once: each call hands out another reference.
    static HOST: OnceLock<u32> = OnceLock::new();
    let host = *HOST.get_or_init(|| unsafe { mach_host_self() });
    let (mut ticks, mut count) = ([0u32; 4], 4);
    // SAFETY: macOS writes at most `count` numbers: for programs, for the system, idle, and for programs with a low priority.
    unsafe { host_statistics(host, HOST_CPU_LOAD_INFO, ticks.as_mut_ptr(), &mut count) };
    let [user, system, idle, nice] = ticks;
    Cores {
        busy: user.wrapping_add(system).wrapping_add(nice),
        idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As printed on an M2, shortened.
    const IOREG: &str = "+-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x10000177e>\n    {\n      \
        \"IOUserClientCreator\" = \"pid 406, WindowServer\"\n      \
        \"AppUsage\" = ({\"API\"=\"Metal\",\"lastSubmittedTime\"=1346,\"accumulatedGPUTime\"=1000},{\"API\"=\"Metal\",\"accumulatedGPUTime\"=5})\n    }\n\
        +-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x10000177f>\n    {\n      \
        \"AppUsage\" = ({\"API\"=\"Metal\",\"accumulatedGPUTime\"=70})\n      \"IOUserClientCreator\" = \"pid 700, Browser\"\n    }\n\
        +-o AGXDeviceUserClient\n    {\n      \"IOUserClientCreator\" = \"pid 700, Browser\"\n      \
        \"AppUsage\" = ({\"API\"=\"Metal\",\"lastSubmittedTime\"=9,\"accumulatedGPUTime\"=1000},{\"API\"=\"GL\",\"accumulatedGPUTime\"=5})\n    }\n\
        +-o AGXDeviceUserClient\n    {\n      \"IOUserClientCreator\" = \"pid 616, ControlCenter\"\n      \"AppUsage\" = ()\n    }\n\
        +-o AGXDeviceUserClient\n    {\n      \"IOUserClientCreator\" = \"pid 9, ekido-engine\"\n      \
        \"AppUsage\" = ({\"API\"=\"Metal\",\"accumulatedGPUTime\"=99})\n    }\n";

    fn look(at: Instant, gpu: &[(&str, u64)], busy: u32, idle: u32) -> Look {
        Look {
            at,
            gpu: gpu.iter().map(|(p, used)| (p.to_string(), *used)).collect(),
            cpu: Cores { busy, idle },
            own: HashMap::new(),
        }
    }

    #[test]
    fn it_reads_what_others_used_without_its_own_engine_and_the_screen() {
        let used = read_gpu(IOREG);
        assert_eq!(used["pid 700, Browser"], 1075);
        assert_eq!(used["pid 616, ControlCenter"], 0);
        assert_eq!(used.len(), 2);
        assert!(read_gpu("").is_empty());
    }

    #[test]
    fn a_game_or_a_build_is_too_much_and_browsing_is_not() {
        let start = Instant::now();
        let later = start + Duration::from_secs(4);
        let second = 1_000_000_000;
        let before = look(start, &[("pid 1, Browser", 50 * second)], u32::MAX, 9);
        let after = |gpu: &[(&str, u64)], busy: u32| {
            let now = look(later, gpu, u32::MAX.wrapping_add(busy), 9 + 3200 - busy);
            (shares(&before, &now), too_much(&before, &now))
        };
        let browser = ("pid 1, Browser", 50 * second + second / 2);
        assert_eq!(after(&[browser], 1280), ((0.125, 0.4), false), "browsing");
        assert!(after(&[browser, ("pid 2, Game", second)], 640).1, "a game");
        assert!(after(&[browser], 2880).1, "a build uses all cores");
        // A program that quit takes its time with it.
        assert_eq!(after(&[], 0), ((0.0, 0.0), false));
    }

    #[test]
    fn an_app_that_opens_is_not_enough() {
        let start = Instant::now();
        let mut seen = Seen::default();
        let (mut busy, mut idle, mut at) = (0, 0, start);
        let mut add = |share: u32| {
            (busy, idle, at) = (busy + share * 32, idle + 3200 - share * 32, at + LOOK);
            seen.add(look(at, &[], busy, idle));
            seen.busy_at
        };
        assert_eq!(add(100), None, "nothing to compare with yet");
        for share in [100, 20, 100, 20] {
            assert_eq!(add(share), None, "an app opens now and then");
        }
        assert_eq!(add(100), None);
        assert_eq!(add(100), Some(start + 7 * LOOK), "a build goes on");
        assert_eq!(add(20), Some(start + 7 * LOOK), "it was then");
        assert_eq!(add(100), Some(start + 7 * LOOK));
        assert_eq!(add(100), Some(start + 10 * LOOK));
    }

    /// The numbers of an M2: eight cores for four seconds are 3200 ticks.
    #[test]
    fn what_the_engine_needs_to_start_is_not_somebody_elses_load() {
        let start = Instant::now();
        let mut before = look(start, &[], 0, 0);
        before.own = read_own(
            "  406  12:03.50 /System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer\n\
             \x20 512 101:02.50 /Applications/My apps/Ekido.app/Contents/MacOS/ekido-mac\n",
        );
        assert_eq!(before.own, HashMap::from([(512, 606_250)]));
        let mut now = look(start + Duration::from_secs(4), &[], 3200, 0);
        now.own = read_own(
            "  512 101:02,90 /Applications/My apps/Ekido.app/Contents/MacOS/ekido-mac\n\
             91108   0:00.70 /Applications/My apps/Ekido.app/Contents/MacOS/ekido-engine\n\
             91110   0:13.50 /System/Library/Frameworks/Metal.framework/XPCServices/MTLCompilerService\n\
             91111   0:13.60 /System/Library/Frameworks/Metal.framework/XPCServices/MTLCompilerService\n\
             91200   0:04.00 /Users/me/.cargo/bin/rustc\n",
        );
        let (_, others) = shares(&before, &now);
        assert!((0.11..0.12).contains(&others), "{others}");
        assert!(!too_much(&before, &now));
        now.own.clear();
        assert!(too_much(&before, &now), "a build that is just as heavy");
    }

    #[test]
    fn this_macs_own_load_can_be_read() {
        let before = super::look();
        std::thread::sleep(Duration::from_millis(300));
        let (gpu, cpu) = shares(&before, &super::look());
        println!("others: {gpu:.2} of the graphics chip, {cpu:.2} of the cores");
        assert!((0.0..=1.0).contains(&cpu) && cpu > 0.0 && gpu >= 0.0);
    }
}
