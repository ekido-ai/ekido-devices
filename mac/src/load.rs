//! Whether the owner needs this Mac's power for something else, such as a game, a video export or an Xcode build. They come first, like games
//! on a PC (`A PC` in devices-v1.md).

use std::collections::HashMap;
use std::ffi::c_int;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// More than this share of the graphics chip's time for other programs is too much. On an M2, browsing took up to 0.18, and a program as heavy as
/// a game 0.64 to 0.88, or 0.31 to 0.57 when it had to share the chip with our engine.
const GPU: f64 = 0.3;
/// The same for the time of all cores, with our own small part in it: up to 0.41 while working on something or in a small Xcode build, up to 0.82
/// in a full Rust build, and 0.98 for a video export.
const CPU: f64 = 0.6;
/// The shares are taken over at least this long (the first one over half of it), so that opening an app doesn't count.
const LOOK: Duration = Duration::from_secs(4);
/// An older look says nothing about now.
const OLD: Duration = Duration::from_secs(20);
/// An export or a build has calm moments. The work goes on after this long without a busy one.
const CALM: Duration = Duration::from_secs(30);
/// What this app itself runs.
const OURS: [&str; 2] = ["ekido-mac", "ekido-engine"];

/// What was used up to one moment.
struct Look {
    at: Instant,
    /// Nanoseconds on the graphics chip, by program.
    gpu: HashMap<String, u64>,
    cpu: Cores,
}

/// Ticks of all cores together.
#[derive(Clone, Copy)]
struct Cores {
    busy: u32,
    idle: u32,
}

struct Seen {
    look: Look,
    busy_at: Option<Instant>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// Asked before each piece and every two seconds during one. The first answer takes a moment, because it needs two looks.
pub fn busy() -> bool {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let last = seen.take();
    let mut busy_at = last.as_ref().and_then(|last| last.busy_at);
    let look = match last {
        Some(last) if last.look.at.elapsed() < LOOK => last.look,
        last => {
            let before = match last {
                Some(last) if last.look.at.elapsed() < OLD => last.look,
                _ => {
                    let look = look();
                    std::thread::sleep(LOOK / 2);
                    look
                }
            };
            let now = look();
            if too_much(&before, &now) {
                busy_at = Some(now.at);
            }
            now
        }
    };
    *seen = Some(Seen { look, busy_at });
    busy_at.is_some_and(|at| at.elapsed() < CALM)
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
    let busy = f64::from(now.cpu.busy.wrapping_sub(before.cpu.busy));
    let idle = f64::from(now.cpu.idle.wrapping_sub(before.cpu.idle));
    (used as f64 / time as f64, busy / (busy + idle).max(1.0))
}

fn look() -> Look {
    let ioreg = crate::mac::output(
        "/usr/sbin/ioreg",
        &["-r", "-c", "AGXDeviceUserClient", "-w0"],
    );
    Look {
        at: Instant::now(),
        gpu: read_gpu(&ioreg.unwrap_or_default()),
        cpu: read_cores(),
    }
}

/// macOS keeps, for each program that uses the graphics chip, how long the chip worked for it. A program can have several entries.
fn read_gpu(ioreg: &str) -> HashMap<String, u64> {
    let mut used = HashMap::new();
    for entry in ioreg.split("+-o ") {
        // Such as "pid 406, WindowServer".
        let Some(program) = entry
            .split_once("\"IOUserClientCreator\" = \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(program, _)| program)
        else {
            continue;
        };
        if OURS.iter().any(|ours| program.ends_with(ours)) {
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
        \"AppUsage\" = ({\"API\"=\"Metal\",\"accumulatedGPUTime\"=70})\n      \"IOUserClientCreator\" = \"pid 406, WindowServer\"\n    }\n\
        +-o AGXDeviceUserClient\n    {\n      \"IOUserClientCreator\" = \"pid 616, ControlCenter\"\n      \"AppUsage\" = ()\n    }\n\
        +-o AGXDeviceUserClient\n    {\n      \"IOUserClientCreator\" = \"pid 9, ekido-engine\"\n      \
        \"AppUsage\" = ({\"API\"=\"Metal\",\"accumulatedGPUTime\"=99})\n    }\n";

    fn look(at: Instant, gpu: &[(&str, u64)], busy: u32, idle: u32) -> Look {
        Look {
            at,
            gpu: gpu.iter().map(|(p, used)| (p.to_string(), *used)).collect(),
            cpu: Cores { busy, idle },
        }
    }

    #[test]
    fn it_reads_what_others_used_and_leaves_out_its_own_engine() {
        let used = read_gpu(IOREG);
        assert_eq!(used["pid 406, WindowServer"], 1075);
        assert_eq!(used["pid 616, ControlCenter"], 0);
        assert_eq!(used.len(), 2);
        assert!(read_gpu("").is_empty());
    }

    #[test]
    fn a_game_or_a_build_is_too_much_and_browsing_is_not() {
        let start = Instant::now();
        let later = start + Duration::from_secs(4);
        let second = 1_000_000_000;
        let before = look(start, &[("pid 1, WindowServer", 50 * second)], u32::MAX, 9);
        let after = |gpu: &[(&str, u64)], busy: u32| {
            let now = look(later, gpu, u32::MAX.wrapping_add(busy), 9 + 3200 - busy);
            (shares(&before, &now), too_much(&before, &now))
        };
        let server = ("pid 1, WindowServer", 50 * second + second / 2);
        assert_eq!(after(&[server], 1280), ((0.125, 0.4), false), "browsing");
        assert!(after(&[server, ("pid 2, Game", second)], 640).1, "a game");
        assert!(after(&[server], 2880).1, "a build uses all cores");
        // A program that quit takes its time with it.
        assert_eq!(after(&[], 0), ((0.0, 0.0), false));
    }

    #[test]
    fn this_macs_own_load_can_be_read() {
        let before = super::look();
        std::thread::sleep(Duration::from_millis(300));
        let (gpu, cpu) = shares(&before, &super::look());
        println!("others: {gpu:.2} of the graphics chip; all: {cpu:.2} of the cores");
        assert!((0.0..=1.0).contains(&cpu) && cpu > 0.0 && gpu >= 0.0);
    }
}
