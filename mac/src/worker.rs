//! The work: asks for a piece, answers it, sends it, and goes on. The window and the terminal commands both run a `Worker` and show its state.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ekido_devices_core::messages::{Condition, Piece, PieceResult, ReleaseReason};

use crate::bulk::{
    self, ActiveEngine, BulkClient, BulkSnapshot, DeviceMeta, EngineAbort, LeaseDeadline,
    LeaseOutcome, PendingResult, ReleaseOutcome, SubmitOutcome,
};
use crate::mac::{self, Blocked};
use crate::{load, platform::unsent};

/// How often the money is asked for while nothing else happens. It can still change then: the server pays after comparing answers.
const MONEY_EVERY: Duration = Duration::from_secs(60);
/// The most a quitting app waits for its piece to be given back. Slower than this only happens when the server can't be reached. Nothing is lost
/// then: finished answers are kept for the next start, and the server gives the same piece again when it is asked for one.
const QUIT_WITHIN: Duration = Duration::from_secs(5);
/// How soon the Mac's own state is read again when it may not work.
const LOOK_AGAIN: u64 = 5;
const BUSY: Blocked = ("Paused — other apps need this Mac", ReleaseReason::Paused);
const WAITING: &str = "Waiting for a bulk piece";
const NO_KEY: &str = "macOS didn't give Ekido its key. Press Start and choose Always Allow.";

pub struct Worker {
    dir: PathBuf,
    /// The terminal has no window to look at.
    print: bool,
    /// What the Mac says about its power, heat and network, and whether other programs need it. A test answers for itself.
    condition: Box<dyn Fn() -> Result<Condition, Blocked> + Send + Sync>,
    busy: fn() -> bool,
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
            condition: Box::new(mac::condition),
            busy: load::busy,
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

    /// Whether a test passes shouldn't depend on the charger.
    #[cfg(test)]
    pub fn plugged_in(mut self) -> Self {
        self.condition = Box::new(|| {
            Ok(Condition {
                charging: true,
                unmetered: true,
                battery_percent: None,
                battery_temp_dc: None,
            })
        });
        self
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

    /// Two copies would join twice, or take pieces with one key, so the second one refuses.
    fn only_copy(&self) -> Result<File, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let lock = File::create(self.dir.join("lock")).map_err(|e| e.to_string())?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(_) => Err("Ekido is already open on this Mac.".to_string()),
        }
    }

    /// Joins with an invite code. A key kept from an earlier try is used again, and one that can't be opened is never replaced.
    pub fn join(&self, invite: &str) -> Result<(), String> {
        // In the window, `run` is the only copy already.
        let running = self.now().running;
        let only_copy = (!running).then(|| self.only_copy()).transpose()?;
        if DeviceMeta::load(&self.dir).is_some() {
            return Err("This Mac has already joined.".to_string());
        }
        check_service(
            std::env::var("EKIDO_DEVICES_URL").ok().as_deref(),
            &bulk::server_url(),
        )?;
        bulk::join_device(&self.dir, invite, Some(&mac::chip()))?;
        drop(only_copy);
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
    pub fn run(&self) -> Result<(), String> {
        let _only_copy = self.only_copy()?;
        self.now().running = true;
        let result = self.work();
        self.now().running = false;
        self.changed.notify_all();
        result
    }

    fn work(&self) -> Result<(), String> {
        let mut client = None;
        let mut unsent = None;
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
                client = Some(connect(&self.dir, &meta)?);
                unsent = unsent::read(&meta.device_id);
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
            if let Some(done) = unsent.take() {
                self.now().shown.active_label = Some(done.label.clone());
                self.deliver(client, done);
                money_at = None;
                continue;
            }
            let engine = bulk::find_engine_binary()?.ok_or("Bulk engine not installed")?;
            let condition = match self.may_work() {
                Ok(condition) => condition,
                Err((why, _)) => {
                    self.rest(why);
                    self.wait(asked, LOOK_AGAIN);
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
        let there = bulk::list_cached_models(&self.dir).contains(&piece.model.sha256);
        self.show(if there {
            "Checking the model"
        } else {
            "Downloading the model"
        });
        // Other programs don't stop a download: it needs neither the chip nor the cores, and what is there already would be lost.
        let stop = self.stop_check(|| false);
        let answered = bulk::ensure_verified_model(&self.dir, &piece.model, &deadline, stop)
            .and_then(|model| {
                self.show("Answering");
                let engine_in_use = ActiveEngine::default();
                let stop = self.stop_check(self.busy);
                bulk::run_engine(engine, &model, &piece, &deadline, &engine_in_use, stop)
            });
        match answered {
            Ok((answers, milliseconds)) => self.deliver(
                client,
                PendingResult {
                    device_id: meta.device_id.clone(),
                    piece_id: piece.piece_id,
                    label: piece.label,
                    result: PieceResult {
                        lease: piece.lease,
                        answers,
                        milliseconds,
                        // Not known yet: it is read right before each try to send this.
                        condition: Condition {
                            charging: false,
                            unmetered: false,
                            battery_percent: None,
                            battery_temp_dc: None,
                        },
                    },
                    expires_unix: deadline.expires_unix(),
                },
            ),
            Err(EngineAbort::Released(reason)) => {
                self.give_back(
                    client,
                    &meta.device_id,
                    &piece.piece_id,
                    piece.lease,
                    reason,
                    &deadline,
                );
            }
            Err(EngineAbort::Failed(why)) => {
                self.problem(Some(why));
                self.give_back(
                    client,
                    &meta.device_id,
                    &piece.piece_id,
                    piece.lease,
                    ReleaseReason::Error,
                    &deadline,
                );
                self.rest(WAITING);
                self.wait(asked, bulk::BACKOFF_MIN_SECS);
            }
        }
    }

    /// Finished answers are kept until it is clear what becomes of them.
    fn deliver(&self, client: &BulkClient, done: PendingResult) {
        let device_id = done.device_id.clone();
        unsent::keep(&done);
        if self.send(client, done) {
            unsent::forget(&device_id);
        }
    }

    /// Tries until the server takes the answers or the piece's time is over. Before every try the Mac says how it is now: when it may not work any
    /// more, or the owner paused, the piece goes back. `false` when the app quits first: then the answers can still be sent after the next start.
    fn send(&self, client: &BulkClient, mut done: PendingResult) -> bool {
        let deadline = done.deadline();
        let mut backoff = 0;
        while !deadline.is_expired() {
            let (asked, paused) = {
                let now = self.now();
                if now.quitting {
                    return false;
                }
                (now.asked, now.shown.paused)
            };
            let state = if paused {
                Err(ReleaseReason::Paused)
            } else {
                match (self.condition)() {
                    // The answers can wait for the network. Without one they couldn't be given back either.
                    Err(mac::OFFLINE) => Ok(None),
                    Err((_, reason)) => Err(reason),
                    Ok(condition) => Ok(Some(condition)),
                }
            };
            let wait = match state {
                Err(reason) => {
                    let (id, lease) = (&done.piece_id, done.result.lease);
                    self.give_back(client, &done.device_id, id, lease, reason, &deadline);
                    return true;
                }
                Ok(None) => {
                    self.show(mac::OFFLINE.0);
                    LOOK_AGAIN
                }
                Ok(Some(condition)) => {
                    done.result.condition = condition;
                    self.show("Sending the answers");
                    match client.submit_result(&done.device_id, &done.piece_id, &done.result) {
                        SubmitOutcome::Accepted => {
                            if self.print {
                                let seconds = done.result.milliseconds as f64 / 1000.0;
                                println!("Sent, after {seconds:.1} s.");
                            }
                            self.problem(None);
                            return true;
                        }
                        SubmitOutcome::Expired => break,
                        SubmitOutcome::Rejected(why) => {
                            self.problem(Some(why));
                            return true;
                        }
                        SubmitOutcome::RetryAfter(seconds) => seconds,
                        SubmitOutcome::Retryable(why) => {
                            self.problem(Some(why));
                            backoff = bulk::next_backoff_secs(backoff);
                            backoff
                        }
                    }
                }
            };
            self.wait(asked, wait.min(deadline.remaining().as_secs()).max(1));
        }
        self.problem(Some(
            "That piece's deadline passed before it could finish.".to_string(),
        ));
        true
    }

    /// Somebody else gets the piece. A server that is too busy to listen is told again when it allows that, as long as the piece's time runs.
    fn give_back(
        &self,
        client: &BulkClient,
        device_id: &str,
        piece_id: &str,
        lease: u32,
        reason: ReleaseReason,
        deadline: &LeaseDeadline,
    ) {
        self.now().shown.active_label = None;
        while !deadline.is_expired() {
            let asked = self.now().asked;
            match client.release_piece(device_id, piece_id, lease, reason) {
                ReleaseOutcome::Done => return,
                ReleaseOutcome::Failed(why) => return self.problem(Some(why)),
                ReleaseOutcome::RetryAfter(_) if self.now().quitting => return,
                ReleaseOutcome::RetryAfter(seconds) => {
                    self.wait(asked, seconds.min(deadline.remaining().as_secs()).max(1));
                }
            }
        }
    }

    /// Whether the Mac may work on a piece now. Sending finished answers only needs `condition`: that doesn't use the chip.
    fn may_work(&self) -> Result<Condition, Blocked> {
        let condition = (self.condition)()?;
        if (self.busy)() {
            Err(BUSY)
        } else {
            Ok(condition)
        }
    }

    /// Whether the piece in hand has to be given back. `bulk.rs` asks after every block of the model it reads, and looking at the battery
    /// starts two programs, so that answer is kept for two seconds.
    fn stop_check(&self, busy: fn() -> bool) -> impl FnMut() -> Option<ReleaseReason> {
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
            let reason = match (self.condition)() {
                // The answers need no network, and without one the piece couldn't be given back.
                Ok(_) | Err(mac::OFFLINE) => busy().then_some(BUSY.1),
                Err((_, reason)) => Some(reason),
            };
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

/// The client for the service this Mac joined.
pub fn connect(dir: &Path, meta: &DeviceMeta) -> Result<BulkClient, String> {
    check_address(&meta.server_url, cfg!(debug_assertions))?;
    let identity = bulk::load_identity(dir).map_err(|_| NO_KEY.to_string())?;
    BulkClient::new(meta.server_url.clone(), identity)
}

/// `device.json` is a plain file, and a debug build may have left the address of another service in it. A release build never goes there.
fn check_address(joined: &str, debug_build: bool) -> Result<(), String> {
    if debug_build || joined == bulk::DEFAULT_SERVER_URL {
        return Ok(());
    }
    Err(format!(
        "This Mac joined {joined}, but this app only works for {}.",
        bulk::DEFAULT_SERVER_URL
    ))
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::SystemTime;

    use ekido_devices_core::messages::Answer;
    use ekido_devices_core::signing::Identity;
    use serde_json::{Value, json};

    use super::*;

    /// Plugged in, on a free network and cool, with this much charge.
    fn fine(percent: u8) -> Result<Condition, Blocked> {
        Ok(Condition {
            charging: true,
            unmetered: true,
            battery_percent: Some(percent),
            battery_temp_dc: Some(300),
        })
    }

    const TAKEN: &str = "200 OK";
    const LATER: &str = "429 Too Many Requests\r\nRetry-After: 1";

    /// The next request, or a failed test when it doesn't come.
    fn next(asked: &Receiver<(String, Value)>) -> (String, Value) {
        asked.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn client(url: &str) -> BulkClient {
        BulkClient::new(url.to_string(), Identity::from_seed(&[7; 32])).unwrap()
    }

    /// A server that gives these answers, one after the other, and tells what it was asked: the last part of the path, and the body.
    fn server(answers: &[&'static str]) -> (String, Receiver<(String, Value)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tell, asked) = channel();
        let answers = answers.to_vec();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap().to_string();
                let mut length = 0;
                while line != "\r\n" {
                    line.clear();
                    request.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                request.read_exact(&mut body).unwrap();
                let what = path.rsplit('/').next().unwrap().to_string();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                let taken = "{\"accepted\":true}";
                write!(
                    stream,
                    "HTTP/1.1 {answer}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{taken}",
                    taken.len()
                )
                .unwrap();
                tell.send((what, body)).unwrap();
            }
        });
        (url, asked)
    }

    /// Finished answers of a device that only this test has.
    fn done(name: &str) -> PendingResult {
        let in_ten_minutes = SystemTime::now() + Duration::from_secs(600);
        PendingResult {
            device_id: format!("test-{}-{name}", std::process::id()),
            piece_id: "piece-1".to_string(),
            label: "Writing product descriptions".to_string(),
            result: PieceResult {
                lease: 4,
                answers: vec![Answer {
                    index: 0,
                    text: "एक लाल शर्ट".to_string(),
                    tokens: 5,
                }],
                milliseconds: 900,
                condition: Condition {
                    charging: false,
                    unmetered: false,
                    battery_percent: None,
                    battery_temp_dc: None,
                },
            },
            expires_unix: LeaseDeadline::from_wall(in_ten_minutes).expires_unix(),
        }
    }

    /// A started worker on a Mac that says this about itself, one answer after the other. The last one stays.
    fn started(name: &str, states: Vec<Result<Condition, Blocked>>) -> Worker {
        let mut worker = worker(name);
        let states = Mutex::new(states);
        worker.condition = Box::new(move || {
            let mut states = states.lock().unwrap();
            if states.len() > 1 {
                states.remove(0)
            } else {
                states[0].clone()
            }
        });
        worker.busy = || false;
        worker.now().shown.paused = false;
        worker
    }

    #[test]
    fn it_says_how_the_mac_is_at_every_try_to_send() {
        let worker = started("tries", vec![fine(80), fine(79)]);
        let (url, asked) = server(&[LATER, TAKEN]);
        worker.deliver(&client(&url), done("tries"));
        for percent in [80, 79] {
            let (what, body) = next(&asked);
            assert_eq!(what, "result");
            assert_eq!(body["condition"], json!(fine(percent).unwrap()));
        }
        assert_eq!(worker.snapshot().error, None);
        assert!(unsent::read(&done("tries").device_id).is_none());
    }

    #[test]
    fn answers_of_a_mac_that_may_not_work_any_more_go_back_with_the_real_reason() {
        for (reason, word) in [
            (ReleaseReason::Warm, "warm"),
            (ReleaseReason::Unplugged, "unplugged"),
            (ReleaseReason::Network, "network"),
        ] {
            // Fine at the first try, and not any more at the second.
            let worker = started(word, vec![fine(80), Err(("Paused", reason))]);
            let (url, asked) = server(&[LATER, TAKEN]);
            worker.deliver(&client(&url), done(word));
            assert_eq!(next(&asked).0, "result");
            assert_eq!(
                next(&asked),
                ("release".to_string(), json!({"lease": 4, "reason": word}))
            );
            assert!(unsent::read(&done(word).device_id).is_none());
        }
    }

    #[test]
    fn a_model_is_fetched_to_the_end_while_other_programs_are_busy() {
        let mut worker = started("fetch", vec![fine(80)]);
        worker.busy = || true;
        let (url, asked) = server(&[TAKEN, TAKEN]);
        // The model is what that server answers to everything.
        let piece = json!({
            "piece_id": "piece-1", "lease": 4, "kind": "bulk", "label": "Writing product descriptions",
            "deadline_seconds": 600, "max_tokens": 8, "rows": [{"index": 0, "prompt": "Red shirt"}],
            "model": {
                "sha256": "11a49f853eb8befe94fef278d487125cd20930b9e41c4c0934394443e7f00878",
                "bytes": 17,
                "url": format!("{url}/model"),
            },
        });
        let meta = DeviceMeta {
            device_id: "test-fetch".to_string(),
            server_url: url.clone(),
        };
        let engine = Path::new("/bin/cat"); // never comes to an answer
        let piece = serde_json::from_value(piece).unwrap();
        worker.answer(&meta, &client(&url), engine, piece);
        assert_eq!(next(&asked).0, "model");
        assert_eq!(bulk::list_cached_models(&worker.dir).len(), 1, "kept");
        let (what, body) = next(&asked);
        assert_eq!(
            (what.as_str(), &body["reason"]),
            ("release", &json!("paused"))
        );
        std::fs::remove_dir_all(&worker.dir).unwrap();
    }

    #[test]
    fn pausing_between_two_tries_gives_the_answers_back() {
        let worker = Arc::new(started("pause", vec![fine(80)]));
        let (url, asked) = server(&["503 Service Unavailable", TAKEN]);
        let sending = std::thread::spawn({
            let worker = Arc::clone(&worker);
            move || worker.deliver(&client(&url), done("pause"))
        });
        assert_eq!(next(&asked).0, "result");
        worker.set_paused(true); // the next try would be in 30 seconds
        assert_eq!(next(&asked).1["reason"], "paused");
        sending.join().unwrap();
    }

    #[test]
    fn without_a_network_finished_answers_wait_for_it() {
        let worker = Arc::new(started("offline", vec![Err(mac::OFFLINE), fine(80)]));
        let (url, asked) = server(&[TAKEN]);
        let sending = std::thread::spawn({
            let worker = Arc::clone(&worker);
            move || worker.deliver(&client(&url), done("offline"))
        });
        while worker.snapshot().status != mac::OFFLINE.0 {
            std::thread::yield_now();
        }
        assert!(asked.try_recv().is_err(), "nothing was asked meanwhile");
        worker.ask(|_| {}); // it looks again now, and not in five seconds
        assert_eq!(next(&asked).0, "result");
        sending.join().unwrap();
    }

    #[test]
    fn answers_that_were_not_sent_are_there_after_a_restart_until_it_is_too_late() {
        let worker = started("restart", vec![fine(80)]);
        let (url, asked) = server(&[]);
        worker.now().quitting = true;
        let mut left = done("restart");
        worker.deliver(&client(&url), left.clone());
        assert!(asked.recv().is_err(), "nothing was sent or given back");
        let kept = unsent::read(&left.device_id).unwrap();
        assert_eq!(
            (&kept.piece_id, &kept.result),
            (&left.piece_id, &left.result)
        );
        assert_eq!(kept.expires_unix, left.expires_unix);

        left.expires_unix = 1;
        unsent::keep(&left);
        assert!(unsent::read(&left.device_id).is_none());
    }

    #[test]
    fn a_restarted_app_sends_first_what_it_had_finished() {
        let worker = Arc::new(started("later", vec![fine(80)]));
        let (url, asked) = server(&[TAKEN; 3]);
        let left = done("later");
        bulk::create_new_identity(worker.dir()).unwrap();
        let meta = json!({"device_id": left.device_id, "server_url": url});
        std::fs::write(worker.dir().join("device.json"), meta.to_string()).unwrap();
        worker.now().shown.joined = true;
        unsent::keep(&left);

        let running = std::thread::spawn({
            let worker = Arc::clone(&worker);
            move || worker.run()
        });
        assert_eq!(next(&asked).1, Value::Null, "the money");
        let (what, body) = next(&asked);
        assert_eq!((what.as_str(), &body["lease"]), ("result", &json!(4)));
        worker.quit();
        let _ = running.join().unwrap(); // without an engine there is no more work
        assert!(unsent::read(&left.device_id).is_none());

        let key = std::fs::read(worker.dir().join("device-key.bin")).unwrap();
        crate::platform::dpapi::forget(&key);
        std::fs::remove_dir_all(worker.dir()).unwrap();
    }

    #[test]
    fn a_server_that_is_too_busy_is_told_again_that_a_piece_comes_back() {
        let worker = started("again", vec![fine(80)]);
        let (url, asked) = server(&[LATER, TAKEN]);
        let deadline = LeaseDeadline::from_now(60);
        worker.give_back(
            &client(&url),
            "device",
            "piece-1",
            4,
            ReleaseReason::Paused,
            &deadline,
        );
        assert_eq!(next(&asked), next(&asked));
        assert_eq!(worker.snapshot().error, None);
    }

    #[test]
    fn other_programs_come_first_and_a_lost_network_does_not_stop_the_answering() {
        let mut worker = started("others", vec![fine(80)]);
        assert_eq!(worker.stop_check(worker.busy)(), None);
        worker.busy = || true;
        assert_eq!(worker.may_work(), Err(BUSY));
        assert_eq!(
            worker.stop_check(worker.busy)(),
            Some(ReleaseReason::Paused)
        );
        assert_eq!(worker.stop_check(|| false)(), None, "a download goes on");
        let mut worker = started("others", vec![Err(mac::OFFLINE)]);
        assert_eq!(worker.may_work(), Err(mac::OFFLINE), "no new piece");
        assert_eq!(
            worker.stop_check(worker.busy)(),
            None,
            "but the one in hand goes on"
        );
        worker.busy = || true;
        assert_eq!(
            worker.stop_check(worker.busy)(),
            Some(ReleaseReason::Paused)
        );
    }

    #[test]
    fn a_release_build_only_goes_to_the_live_service() {
        let (live, other) = (bulk::DEFAULT_SERVER_URL, "http://127.0.0.1:8030");
        assert!(check_address(live, false).is_ok());
        assert!(check_address(other, true).is_ok());
        assert!(check_address(other, false).unwrap_err().contains(other));
    }

    #[test]
    fn a_terminal_does_not_join_while_ekido_is_open() {
        let window = worker("two-joins");
        let _open = window.only_copy().unwrap();
        let terminal = Worker::new(window.dir().to_path_buf(), false);
        assert_eq!(
            terminal.join("invite"),
            Err("Ekido is already open on this Mac.".to_string())
        );
        assert!(!window.dir().join("device-key.bin").exists());
        std::fs::remove_dir_all(window.dir()).unwrap();
    }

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
        assert_eq!(
            worker.stop_check(worker.busy)(),
            Some(ReleaseReason::Paused)
        );
        worker.now().shown.paused = false;
        worker.now().quitting = true;
        assert_eq!(
            worker.stop_check(worker.busy)(),
            Some(ReleaseReason::Paused)
        );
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
