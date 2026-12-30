//! The work: asks for a piece, answers it, sends it, and goes on. The window and the terminal commands both run a `Worker` and show its state.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ekido_devices_core::messages::{Condition, Piece, PieceResult, ReleaseReason};

use crate::bulk::{
    self, ActiveEngine, BulkClient, BulkSnapshot, DeviceMeta, EngineAbort, LeaseDeadline,
    LeaseOutcome, ReleaseOutcome, SubmitOutcome,
};
use crate::mac;

/// How often the money is asked for while nothing else happens. It can still change then: the server pays after comparing answers.
const MONEY_EVERY: Duration = Duration::from_secs(60);
/// The most a quitting app waits for its piece to be given back.
const QUIT_WITHIN: Duration = Duration::from_secs(5);
const WAITING: &str = "Waiting for a bulk piece";
const NO_KEY: &str = "macOS didn't give Ekido its key. Press Start and choose Always Allow.";

pub struct Worker {
    dir: PathBuf,
    /// The terminal has no window to look at.
    print: bool,
    now: Mutex<Now>,
    changed: Condvar,
}

struct Now {
    shown: BulkSnapshot,
    /// Goes up when the owner starts, pauses, joins or quits, so a wait can end early.
    asked: u64,
    running: bool,
    quitting: bool,
}

impl Worker {
    pub fn new(dir: PathBuf, print: bool) -> Self {
        let joined = DeviceMeta::load(&dir).is_some();
        let status = if joined {
            "Ready to start earning"
        } else {
            "Not joined yet"
        };
        let shown = BulkSnapshot {
            joined,
            paused: true,
            status: status.to_string(),
            ..Default::default()
        };
        Self {
            dir,
            print,
            now: Mutex::new(Now {
                shown,
                asked: 0,
                running: false,
                quitting: false,
            }),
            changed: Condvar::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn snapshot(&self) -> BulkSnapshot {
        self.now().shown.clone()
    }

    /// Shows a state without working, to look at the window in it.
    #[cfg(test)]
    pub fn pretend(&self, shown: BulkSnapshot) {
        self.now().shown = shown;
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ask(&self, change: impl FnOnce(&mut Now)) {
        let mut now = self.now();
        change(&mut now);
        now.asked += 1;
        self.changed.notify_all();
    }

    /// Joins with an invite code. A key kept from an earlier try is used again, and one that can't be opened is never replaced.
    pub fn join(&self, invite: &str) -> Result<(), String> {
        if DeviceMeta::load(&self.dir).is_some() {
            return Err("This Mac has already joined.".to_string());
        }
        check_service(
            std::env::var("EKIDO_DEVICES_URL").ok().as_deref(),
            &bulk::server_url(),
        )?;
        bulk::join_device(&self.dir, invite, Some(&mac::chip()))?;
        self.ask(|now| {
            now.shown.joined = true;
            now.shown.status = "Ready to start earning".to_string();
        });
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) {
        self.ask(|now| {
            now.shown.paused = paused;
            now.shown.status = if paused { "Paused by you" } else { WAITING }.to_string();
        });
    }

    /// Gives back the piece in hand and stops. `run` is on another thread, and this waits for it.
    pub fn quit(&self) {
        self.ask(|now| now.quitting = true);
        let _ = self
            .changed
            .wait_timeout_while(self.now(), QUIT_WITHIN, |now| now.running);
    }

    /// For the window: after a problem that only the owner can solve, the work waits for Start and tries again.
    pub fn run_until_quit(&self) {
        while let Err(why) = self.run() {
            self.problem(Some(why));
            let asked = {
                let mut now = self.now();
                now.shown.paused = true;
                now.shown.status = "Ready to start earning".to_string();
                now.asked
            };
            self.wait(asked, 86_400);
        }
    }

    /// Works until `quit`, or until something is wrong that asking again doesn't solve.
    /// Two copies would take pieces with one key, so the second one refuses.
    pub fn run(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let only_copy = File::create(self.dir.join("lock")).map_err(|e| e.to_string())?;
        if only_copy.try_lock().is_err() {
            return Err("Ekido is already open on this Mac.".to_string());
        }
        self.now().running = true;
        let result = self.work();
        self.now().running = false;
        self.changed.notify_all();
        result
    }

    fn work(&self) -> Result<(), String> {
        let mut client = None;
        let mut money_at: Option<Instant> = None;
        let mut backoff = 0;
        loop {
            let (asked, joined, paused) = {
                let now = self.now();
                if now.quitting {
                    return Ok(());
                }
                (now.asked, now.shown.joined, now.shown.paused)
            };
            let Some(meta) = DeviceMeta::load(&self.dir).filter(|_| joined) else {
                self.wait(asked, 60);
                continue;
            };
            if client.is_none() {
                // macOS may ask the owner whether Ekido may have its key. After a no it isn't asked again until the owner presses Start.
                let identity = bulk::load_identity(&self.dir).map_err(|_| NO_KEY.to_string())?;
                client = Some(BulkClient::new(meta.server_url.clone(), identity)?);
            }
            let client = client.as_ref().expect("made above");
            if money_at.is_none_or(|at| at.elapsed() >= MONEY_EVERY) {
                money_at = Some(Instant::now());
                self.ask_for_money(client, &meta.device_id, paused);
            }
            if paused {
                self.now().shown.active_label = None;
                self.wait(asked, MONEY_EVERY.as_secs());
                continue;
            }
            let engine = bulk::find_engine_binary()?.ok_or("Bulk engine not installed")?;
            let condition = match mac::condition() {
                Ok(condition) => condition,
                Err((why, _)) => {
                    self.rest(why);
                    self.wait(asked, 5);
                    continue;
                }
            };
            let models = bulk::list_cached_models(&self.dir);
            match client.lease(&meta.device_id, condition, models, Vec::new()) {
                Ok(LeaseOutcome::Piece(piece)) => {
                    backoff = 0;
                    self.problem(None);
                    self.answer(&meta, client, &engine, piece);
                    money_at = None;
                }
                Ok(LeaseOutcome::Empty) => {
                    self.problem(None);
                    self.rest(WAITING);
                    backoff = bulk::next_backoff_secs(backoff);
                    self.wait(asked, backoff);
                }
                Ok(LeaseOutcome::RetryAfter(seconds)) => {
                    self.rest(WAITING);
                    self.wait(asked, seconds);
                }
                Ok(LeaseOutcome::NotAllowed(why)) => {
                    self.rest(&why);
                    self.wait(asked, bulk::BACKOFF_MIN_SECS);
                }
                Err(why) => {
                    self.rest(WAITING);
                    self.problem(Some(why));
                    backoff = bulk::next_backoff_secs(backoff);
                    self.wait(asked, backoff);
                }
            }
        }
    }

    /// When this fails the old amounts stay, and the owner sees why. While paused nothing else takes that message away again.
    fn ask_for_money(&self, client: &BulkClient, device_id: &str, paused: bool) {
        match client.me(device_id) {
            Ok(me) => {
                self.now().shown.apply_me(&me);
                if paused {
                    self.problem(None);
                }
            }
            Err(why) => self.problem(Some(why)),
        }
    }

    /// Answers one piece and sends it, or gives it back. A piece that was sent stays on the screen until it is clear whether there is another
    /// one, so the window doesn't flash between two pieces.
    fn answer(&self, meta: &DeviceMeta, client: &BulkClient, engine: &Path, piece: Piece) {
        let _awake = mac::stay_awake();
        let asked = self.now().asked;
        let deadline = LeaseDeadline::from_now(piece.deadline_seconds);
        self.now().shown.active_label = Some(piece.label.clone());
        if self.print {
            println!("{}: {} rows", piece.label, piece.rows.len());
        }
        self.show("Checking the model");
        let mut stop = self.stop_check();
        let answered = bulk::ensure_verified_model(&self.dir, &piece.model, &deadline, &mut stop)
            .and_then(|model| {
                self.show("Answering");
                let engine_in_use = ActiveEngine::default();
                bulk::run_engine(engine, &model, &piece, &deadline, &engine_in_use, &mut stop)
            });
        let mut wait = None;
        let give_back = match answered {
            Ok((answers, milliseconds)) => {
                self.show("Sending the answers");
                // Unplugged just after the last row: the answers are done, so they are still sent.
                let condition = mac::condition().unwrap_or(Condition {
                    charging: true,
                    unmetered: true,
                    battery_percent: None,
                    battery_temp_dc: None,
                });
                let result = PieceResult {
                    lease: piece.lease,
                    answers,
                    milliseconds,
                    condition,
                };
                self.send(client, &meta.device_id, &piece.piece_id, &result, &deadline)
            }
            Err(EngineAbort::Released(reason)) => Some(reason),
            Err(EngineAbort::Failed(why)) => {
                self.problem(Some(why));
                wait = Some(bulk::BACKOFF_MIN_SECS);
                Some(ReleaseReason::Error)
            }
        };
        if let Some(reason) = give_back {
            self.now().shown.active_label = None;
            if let ReleaseOutcome::Failed(why) =
                client.release_piece(&meta.device_id, &piece.piece_id, piece.lease, reason)
            {
                self.problem(Some(why));
            }
        }
        if let Some(seconds) = wait {
            self.rest(WAITING);
            self.wait(asked, seconds);
        }
    }

    /// Tries until the server takes the answers or the piece's time is over. Gives a reason to give the piece back when the app quits first.
    fn send(
        &self,
        client: &BulkClient,
        device_id: &str,
        piece_id: &str,
        result: &PieceResult,
        deadline: &LeaseDeadline,
    ) -> Option<ReleaseReason> {
        let mut backoff = 0;
        while !deadline.is_expired() {
            let asked = self.now().asked;
            let wait = match client.submit_result(device_id, piece_id, result) {
                SubmitOutcome::Accepted => {
                    if self.print {
                        println!("Sent, after {:.1} s.", result.milliseconds as f64 / 1000.0);
                    }
                    self.problem(None);
                    return None;
                }
                SubmitOutcome::Expired => break,
                SubmitOutcome::Rejected(why) => {
                    self.problem(Some(why));
                    return None;
                }
                SubmitOutcome::RetryAfter(seconds) => seconds,
                SubmitOutcome::Retryable(why) => {
                    self.problem(Some(why));
                    backoff = bulk::next_backoff_secs(backoff);
                    backoff
                }
            };
            if self.now().quitting {
                return Some(ReleaseReason::Paused);
            }
            self.wait(asked, wait.min(deadline.remaining().as_secs()).max(1));
        }
        self.problem(Some(
            "That piece's deadline passed before it could finish.".to_string(),
        ));
        None
    }

    /// Whether the piece in hand has to be given back. `bulk.rs` asks after every block of the model it reads, and looking at the battery
    /// starts two programs, so that answer is kept for two seconds.
    fn stop_check(&self) -> impl FnMut() -> Option<ReleaseReason> {
        let mut last: Option<(Instant, Option<ReleaseReason>)> = None;
        move || {
            let stopped = {
                let now = self.now();
                now.shown.paused || now.quitting
            };
            if stopped {
                return Some(ReleaseReason::Paused);
            }
            if let Some((at, reason)) = last
                && at.elapsed() < Duration::from_secs(2)
            {
                return reason;
            }
            let reason = mac::condition().err().map(|(_, reason)| reason);
            last = Some((Instant::now(), reason));
            reason
        }
    }

    /// Shows a state in which there is no piece in hand.
    fn rest(&self, status: &str) {
        self.now().shown.active_label = None;
        self.show(status);
    }

    fn show(&self, status: &str) {
        let mut now = self.now();
        // What the owner chose stays on the screen until the piece in hand is given back.
        if now.shown.paused || now.shown.status == status {
            return;
        }
        now.shown.status = status.to_string();
        if self.print {
            println!("{status}");
        }
    }

    fn problem(&self, why: Option<String>) {
        let mut now = self.now();
        if self.print
            && let Some(why) = &why
            && now.shown.error.as_ref() != Some(why)
        {
            eprintln!("{why}");
        }
        now.shown.error = why;
    }

    /// Ends early when the owner asks for something after `asked` was read.
    fn wait(&self, asked: u64, seconds: u64) {
        let _ = self
            .changed
            .wait_timeout_while(self.now(), Duration::from_secs(seconds), |now| {
                now.asked == asked
            });
    }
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

    fn worker(name: &str) -> Worker {
        let dir =
            std::env::temp_dir().join(format!("ekido-mac-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Worker::new(dir, false)
    }

    #[test]
    fn a_wait_ends_when_the_owner_asks_for_something() {
        let worker = worker("wait");
        let asked = worker.now().asked;
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| worker.wait(asked, 60));
            worker.set_paused(false);
        });
        worker.wait(asked, 60); // asked before the wait began: it doesn't wait at all
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_paused_app_says_why_there_is_no_money_to_show() {
        let worker = worker("money");
        // Nothing listens on port 9.
        let client = BulkClient::new(
            "http://127.0.0.1:9".to_string(),
            ekido_devices_core::signing::Identity::from_seed(&[7; 32]),
        );
        worker.ask_for_money(&client.unwrap(), "device", true);
        let shown = worker.snapshot();
        assert_eq!(shown.error.as_deref(), Some("Could not reach bulk server."));
        assert_eq!(shown.today_label(), "₹—");
    }

    #[test]
    fn pausing_and_quitting_give_the_piece_back() {
        let worker = worker("stop");
        worker.now().shown.paused = true;
        assert_eq!(worker.stop_check()(), Some(ReleaseReason::Paused));
        worker.now().shown.paused = false;
        worker.now().quitting = true;
        assert_eq!(worker.stop_check()(), Some(ReleaseReason::Paused));
    }

    #[test]
    fn quitting_ends_the_work_and_a_second_copy_refuses() {
        let worker = worker("quit");
        let copy = Worker::new(worker.dir().to_path_buf(), false);
        std::thread::scope(|scope| {
            let running = scope.spawn(|| worker.run());
            while !worker.now().running {
                std::thread::yield_now();
            }
            assert!(copy.run().is_err());
            worker.quit();
            assert_eq!(running.join().unwrap(), Ok(()));
        });
        std::fs::remove_dir_all(worker.dir()).unwrap();
    }
}
