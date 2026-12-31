//! Ekido for Mac: join with an invite, then answer pieces of bulk runs on the graphics chip.
//!
//! The client, the engine, the colours, the text box and the Hindi are the Windows app's. The window and the work loop are the Mac's own.

#[path = "../../windows/src/bulk.rs"]
#[allow(dead_code)]
mod bulk;
#[path = "../../windows/src/i18n.rs"]
mod i18n;
#[path = "../../windows/src/input.rs"]
#[allow(dead_code)]
mod input;
mod load;
mod mac;
mod network;
mod platform;
#[path = "../../windows/src/theme.rs"]
#[allow(dead_code)]
mod theme;
mod ui;
mod worker;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use bulk::DeviceMeta;
use worker::Worker;

const USAGE: &str = "usage: ekido-mac                       opens the window\n\
  \x20      ekido-mac join                  asks for the invite code\n\
  \x20      ekido-mac work | earned\n\
  In a debug build only:\n\
  EKIDO_ENGINE_BIN     another ekido-engine than the one beside this program\n\
  EKIDO_DEVICES_URL    another device service, such as http://127.0.0.1:8030 for fake/phones.mjs";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result =
        data_dir().and_then(
            |dir| match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                [] => {
                    let worker = Arc::new(Worker::new(dir, false));
                    quit_on_signal(&worker)?;
                    ui::run(worker);
                    Ok(())
                }
                ["join"] => {
                    Worker::new(dir, true).join(&ask_for_invite()?)?;
                    println!("Joined. Run: ekido-mac work");
                    Ok(())
                }
                ["work"] => work(dir),
                ["earned"] => earned(&dir),
                _ => Err(USAGE.to_string()),
            },
        );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

/// The code isn't taken as an argument: the shell would keep it in its history, and other programs could read it.
fn ask_for_invite() -> Result<String, String> {
    eprint!("Invite code: ");
    let mut invite = String::new();
    std::io::stdin()
        .read_line(&mut invite)
        .map_err(|e| e.to_string())?;
    Ok(invite)
}

fn data_dir() -> Result<PathBuf, String> {
    if let Some(other) = std::env::var_os("EKIDO_DATA_DIR") {
        return Ok(other.into());
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Application Support/Ekido"))
}

/// Ctrl-C and `kill` give the piece in hand back first, like quitting from the menu.
fn quit_on_signal(worker: &Arc<Worker>) -> Result<(), String> {
    let worker = Arc::clone(worker);
    ctrlc::set_handler(move || {
        worker.quit();
        std::process::exit(0);
    })
    .map_err(|e| e.to_string())
}

fn work(dir: PathBuf) -> Result<(), String> {
    joined(&dir)?;
    let worker = Arc::new(Worker::new(dir, true));
    quit_on_signal(&worker)?;
    worker.set_paused(false);
    println!("Asking for pieces. Ctrl-C stops.");
    worker.run()
}

fn joined(dir: &std::path::Path) -> Result<DeviceMeta, String> {
    DeviceMeta::load(dir).ok_or("This Mac hasn't joined yet. Run: ekido-mac join".to_string())
}

fn earned(dir: &std::path::Path) -> Result<(), String> {
    let meta = joined(dir)?;
    let me = worker::connect(dir, &meta)?.me(&meta.device_id)?;
    println!("Test money, for answers that were accepted.");
    println!(
        "Today: {} ({} rows)",
        bulk::format_milli_paise(me.today.milli_paise),
        me.today.rows
    );
    println!(
        "In all: {} ({} rows)",
        bulk::format_milli_paise(me.total.milli_paise),
        me.total.rows
    );
    Ok(())
}
