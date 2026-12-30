//! Ekido for Mac, first step: join with an invite, then answer pieces on the graphics chip.
//!
//! The work itself is the Windows app's `bulk.rs` and engine, used as they are. Only two things differ on a Mac: it joins as `mac`, and the
//! device key is kept in the Keychain.

#[path = "../../windows/src/bulk.rs"]
#[allow(dead_code)]
mod bulk;
mod mac;
mod platform;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bulk::{BulkClient, DeviceMeta, EngineAbort, LeaseOutcome};
use ekido_devices_core::messages::{Condition, PieceResult, ReleaseReason};

const USAGE: &str = "usage: ekido-mac join <invite code> | work | earned\n\
  EKIDO_ENGINE_BIN     the built ekido-engine (needed for `work`)\n\
  EKIDO_DEVICES_URL    another device service, e.g. http://127.0.0.1:8030 for fake/phones.mjs";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["join", invite] => join(invite),
        ["work"] => work(),
        ["earned"] => earned(),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn data_dir() -> Result<PathBuf, String> {
    if let Some(other) = std::env::var_os("EKIDO_DATA_DIR") {
        return Ok(other.into());
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Application Support/Ekido"))
}

fn client() -> Result<(PathBuf, DeviceMeta, BulkClient), String> {
    let dir = data_dir()?;
    let meta = DeviceMeta::load(&dir).ok_or("This Mac hasn't joined yet. Run: ekido-mac join <invite code>")?;
    let client = BulkClient::new(meta.server_url.clone(), bulk::load_or_create_identity(&dir)?)?;
    Ok((dir, meta, client))
}

fn join(invite: &str) -> Result<(), String> {
    let dir = data_dir()?;
    if DeviceMeta::load(&dir).is_some() {
        return Err("This Mac has already joined.".to_string());
    }
    let url = bulk::server_url();
    let device_id = mac::join(&url, &bulk::load_or_create_identity(&dir)?, invite)?;
    DeviceMeta { device_id, server_url: url }.save(&dir)?;
    println!("Joined. Run: ekido-mac work");
    Ok(())
}

fn earned() -> Result<(), String> {
    let (_, meta, client) = client()?;
    let me = client.me(&meta.device_id)?;
    println!("Today: {} ({} rows)", bulk::format_milli_paise(me.today.milli_paise), me.today.rows);
    println!("In all: {} ({} rows)", bulk::format_milli_paise(me.total.milli_paise), me.total.rows);
    Ok(())
}

/// Why a piece in hand has to be given back, if it does.
fn stop_reason(condition: &Condition) -> Option<ReleaseReason> {
    if !condition.charging {
        Some(ReleaseReason::Unplugged)
    } else {
        (!condition.may_work()).then_some(ReleaseReason::Warm)
    }
}

/// Asks for a piece, answers it, sends it, and goes on until stopped with Ctrl-C. A piece left behind goes to another device after its deadline.
fn work() -> Result<(), String> {
    let (dir, meta, client) = client()?;
    let engine = std::env::var_os("EKIDO_ENGINE_BIN").map(PathBuf::from).filter(|p| p.is_file()).ok_or("Set EKIDO_ENGINE_BIN to the built ekido-engine.")?;
    let mut wait = 0;
    loop {
        let condition = mac::condition();
        if !condition.may_work() {
            println!("{}", if condition.charging { "Too warm: waiting to cool down." } else { "Unplugged: waiting for power." });
            std::thread::sleep(Duration::from_secs(30));
            continue;
        }
        match client.lease(&meta.device_id, condition, bulk::list_cached_models(&dir), Vec::new())? {
            LeaseOutcome::Empty => {
                wait = bulk::next_backoff_secs(wait);
                println!("Nothing to do. Asking again in {wait} s.");
                std::thread::sleep(Duration::from_secs(wait));
            }
            LeaseOutcome::RetryAfter(seconds) => std::thread::sleep(Duration::from_secs(seconds)),
            LeaseOutcome::NotAllowed(why) => return Err(why),
            LeaseOutcome::Piece(piece) => {
                wait = 0;
                println!("{}: {} rows", piece.label, piece.rows.len());
                let answered = bulk::ensure_verified_model(&dir, &piece.model).map_err(EngineAbort::Failed).and_then(|model| {
                    bulk::run_engine(&engine, &model, &piece, || stop_reason(&mac::condition()))
                });
                match answered {
                    Ok((answers, milliseconds)) => {
                        let result = PieceResult { lease: piece.lease, answers, milliseconds, condition: mac::condition() };
                        client.submit_result(&meta.device_id, &piece.piece_id, &result)?;
                        println!("Sent, after {:.1} s.", milliseconds as f64 / 1000.0);
                    }
                    Err(EngineAbort::Released(reason)) => client.release_piece(&meta.device_id, &piece.piece_id, piece.lease, reason)?,
                    Err(EngineAbort::Failed(why)) => {
                        client.release_piece(&meta.device_id, &piece.piece_id, piece.lease, ReleaseReason::Error)?;
                        return Err(why);
                    }
                }
            }
        }
    }
}
