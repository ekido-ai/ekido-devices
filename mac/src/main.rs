//! Ekido for Mac, first step: join with an invite, then answer pieces on the graphics chip.
//!
//! The work itself is the Windows app's `bulk.rs` and engine, used as they are. Only two things differ on a Mac: it joins as `mac`, and the
//! device key is kept in the Keychain.

#[path = "../../windows/src/bulk.rs"]
#[allow(dead_code)]
mod bulk;
mod mac;
mod platform;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bulk::{
    ActiveEngine, BulkClient, DeviceMeta, EngineAbort, LeaseDeadline, LeaseOutcome, ReleaseOutcome,
    SubmitOutcome,
};
use ekido_devices_core::messages::{Condition, Piece, PieceResult, ReleaseReason};
use ekido_devices_core::signing::Identity;

const USAGE: &str = "usage: ekido-mac join <invite code> | work | earned\n\
  EKIDO_ENGINE_BIN     the built ekido-engine (needed for `work`)\n\
  EKIDO_DEVICES_URL    another device service, in a debug build only: http://127.0.0.1:8030 for fake/phones.mjs";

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
    let meta = DeviceMeta::load(&dir)
        .ok_or("This Mac hasn't joined yet. Run: ekido-mac join <invite code>")?;
    let client = BulkClient::new(meta.server_url.clone(), bulk::load_identity(&dir)?)?;
    Ok((dir, meta, client))
}

fn join(invite: &str) -> Result<(), String> {
    let dir = data_dir()?;
    if DeviceMeta::load(&dir).is_some() {
        return Err("This Mac has already joined.".to_string());
    }
    let url = bulk::server_url();
    check_service(std::env::var("EKIDO_DEVICES_URL").ok().as_deref(), &url)?;
    let device_id = mac::join(&url, &identity(&dir)?, invite)?;
    DeviceMeta {
        device_id,
        server_url: url,
    }
    .save(&dir)?;
    println!("Joined. Run: ekido-mac work");
    Ok(())
}

/// A release build always uses the live service, and a debug build does too when the address is mistyped. Somebody who asked for another
/// service must not join the live one by accident.
fn check_service(asked: Option<&str>, url: &str) -> Result<(), String> {
    match asked {
        Some(asked) if bulk::validate_server_url(asked).as_deref() != Ok(url) => Err(format!(
            "EKIDO_DEVICES_URL is \"{asked}\", but this build would join {url}. Another service needs a debug build and a correct address."
        )),
        _ => Ok(()),
    }
}

fn earned() -> Result<(), String> {
    let (_, meta, client) = client()?;
    let me = client.me(&meta.device_id)?;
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

/// The key kept from an earlier try, or a new one. A key that is there but can't be opened is never replaced.
fn identity(dir: &Path) -> Result<Identity, String> {
    if dir.join("device-key.bin").exists() {
        bulk::load_identity(dir)
    } else {
        bulk::create_new_identity(dir)
    }
}

/// Asks for a piece, answers it, sends it, and goes on until stopped with Ctrl-C. A piece left behind goes to another device after its deadline.
fn work() -> Result<(), String> {
    let (dir, meta, client) = client()?;
    let engine = std::env::var_os("EKIDO_ENGINE_BIN")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .ok_or("Set EKIDO_ENGINE_BIN to the built ekido-engine.")?;
    let mut wait = 0;
    loop {
        let condition = match mac::condition() {
            Ok(condition) => condition,
            Err((why, _)) => {
                println!("{why}");
                pause(30);
                continue;
            }
        };
        let lease = match client.lease(
            &meta.device_id,
            condition,
            bulk::list_cached_models(&dir),
            Vec::new(),
        ) {
            Ok(lease) => lease,
            Err(why) => {
                wait = bulk::next_backoff_secs(wait);
                eprintln!("{why} Trying again in {wait} s.");
                pause(wait);
                continue;
            }
        };
        match lease {
            LeaseOutcome::Empty => {
                wait = bulk::next_backoff_secs(wait);
                println!("Nothing to do. Asking again in {wait} s.");
                pause(wait);
            }
            LeaseOutcome::RetryAfter(seconds) => pause(seconds),
            LeaseOutcome::NotAllowed(why) => {
                println!("{why}");
                pause(bulk::BACKOFF_MIN_SECS);
            }
            LeaseOutcome::Piece(piece) => {
                wait = 0;
                println!("{}: {} rows", piece.label, piece.rows.len());
                answer(&dir, &meta, &client, &engine, piece)?;
            }
        }
    }
}

/// Whether the piece in hand has to be given back. `bulk.rs` asks after every block of the model it reads, and looking at the battery
/// starts two programs, so an answer is kept for two seconds.
fn stop_check() -> impl FnMut() -> Option<ReleaseReason> {
    let mut last: Option<(Instant, Option<ReleaseReason>)> = None;
    move || match last {
        Some((at, reason)) if at.elapsed() < Duration::from_secs(2) => reason,
        _ => {
            let reason = mac::condition().err().map(|(_, reason)| reason);
            last = Some((Instant::now(), reason));
            reason
        }
    }
}

/// Answers one piece and sends it, or gives it back.
fn answer(
    dir: &Path,
    meta: &DeviceMeta,
    client: &BulkClient,
    engine: &Path,
    piece: Piece,
) -> Result<(), String> {
    let deadline = LeaseDeadline::from_now(piece.deadline_seconds);
    let mut stop = stop_check();
    let answered =
        bulk::ensure_verified_model(dir, &piece.model, &deadline, &mut stop).and_then(|model| {
            bulk::run_engine(
                engine,
                &model,
                &piece,
                &deadline,
                &ActiveEngine::default(),
                &mut stop,
            )
        });
    let give_back = |reason| match client.release_piece(
        &meta.device_id,
        &piece.piece_id,
        piece.lease,
        reason,
    ) {
        ReleaseOutcome::Failed(why) => eprintln!("Could not give the piece back: {why}"),
        ReleaseOutcome::Done | ReleaseOutcome::RetryAfter(_) => {}
    };
    match answered {
        Ok((answers, milliseconds)) => {
            // Unplugged just after the last row: the answers are done, so they are still sent.
            let condition = mac::condition().unwrap_or(Condition {
                charging: true,
                unmetered: true,
                battery_percent: None,
                battery_temp_dc: None,
            });
            send(
                client,
                &meta.device_id,
                &piece.piece_id,
                &PieceResult {
                    lease: piece.lease,
                    answers,
                    milliseconds,
                    condition,
                },
                &deadline,
            );
        }
        Err(EngineAbort::Released(reason)) => give_back(reason),
        Err(EngineAbort::Failed(why)) => {
            give_back(ReleaseReason::Error);
            return Err(why);
        }
    }
    Ok(())
}

/// Tries again until the server takes the answers or the piece's time is over.
fn send(
    client: &BulkClient,
    device_id: &str,
    piece_id: &str,
    result: &PieceResult,
    deadline: &LeaseDeadline,
) {
    let mut backoff = 0;
    while !deadline.is_expired() {
        let wait = match client.submit_result(device_id, piece_id, result) {
            SubmitOutcome::Accepted => {
                return println!("Sent, after {:.1} s.", result.milliseconds as f64 / 1000.0);
            }
            SubmitOutcome::Expired => {
                return println!("Too late: the piece went to another device.");
            }
            SubmitOutcome::Rejected(why) => {
                return eprintln!("The server refused the answers: {why}");
            }
            SubmitOutcome::RetryAfter(seconds) => seconds,
            SubmitOutcome::Retryable(why) => {
                eprintln!("{why}");
                backoff = bulk::next_backoff_secs(backoff);
                backoff
            }
        };
        pause(wait.min(deadline.remaining().as_secs()).max(1));
    }
    println!("Too late: the answers could not be sent in time.");
}

fn pause(seconds: u64) {
    std::thread::sleep(Duration::from_secs(seconds));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_joins_the_live_service_when_another_was_asked_for() {
        let (live, stand_in) = (bulk::DEFAULT_SERVER_URL, "http://127.0.0.1:8030");
        assert!(check_service(None, live).is_ok());
        assert!(check_service(Some("http://127.0.0.1:8030/"), stand_in).is_ok());
        assert!(
            check_service(Some(stand_in), live).is_err(),
            "a release build"
        );
        assert!(
            check_service(Some("127.0.0.1:8030"), live).is_err(),
            "a mistyped address"
        );
    }
}
