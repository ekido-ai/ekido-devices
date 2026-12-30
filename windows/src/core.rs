//! Install, start, pause and watch the provider kit. Nothing here draws anything.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::bulk::{self, BulkClient, BulkSnapshot, DeviceMeta, EngineAbort, LeaseOutcome};
use crate::config::{
    Settings, clean_game_list, clean_provider_name, validate_coordinator_url, validate_price,
};
use crate::earnings::EarningsSummary;
use crate::paths::{self, AppPaths};
use crate::process::{self, ActiveProcess};
use crate::state::{
    InnerState, PauseReason, SharedState, Snapshot, State, extract_wallet_address, now_unix,
};
use crate::{earnings, games, gpu, kit, shell};

#[derive(Clone)]
pub struct AppContext {
    pub state: SharedState,
    pub paths: AppPaths,
    pub process: ActiveProcess,
    /// Held while starting or stopping the worker, so a Pause can't slip between a start's checks
    /// and its new process.
    switching: Arc<Mutex<()>>,
}

/// What the settings form holds, before it is checked.
pub struct SettingsPatch {
    pub provider_name: String,
    pub coordinator_url: String,
    pub price_per_step: String,
    pub pause_for_games: bool,
    pub extra_games: Vec<String>,
    pub resume_delay_secs: u64,
}

impl AppContext {
    pub fn load() -> Result<Self, String> {
        let paths = AppPaths::resolve()?;
        let had_settings = paths.settings_file.is_file();
        let settings = Settings::load(&paths.settings_file);
        if !had_settings {
            // Save the generated unique name right away so later launches reuse the same identity.
            let _ = settings.save(&paths.settings_file);
        }
        let earnings = EarningsSummary::load(&paths.earnings_cache);
        let kit_installed = paths.is_kit_installed();
        let start_with_windows = shell::is_start_with_windows();
        let device_linked = paths.device_linked_file().is_file();
        let engine_ready = bulk::find_engine_binary().is_some();
        let bulk = match DeviceMeta::load(&paths.data_dir) {
            Some(meta) => BulkSnapshot {
                joined: true,
                device_id: Some(meta.device_id),
                engine_ready,
                status: if engine_ready {
                    "Ready for bulk pieces".to_string()
                } else {
                    "Bulk engine not installed".to_string()
                },
                ..BulkSnapshot::default()
            },
            None => BulkSnapshot {
                engine_ready,
                ..BulkSnapshot::default()
            },
        };
        Ok(Self {
            state: Arc::new(Mutex::new(InnerState::new(
                settings,
                earnings,
                kit_installed,
                start_with_windows,
                device_linked,
                bulk,
            ))),
            paths,
            process: ActiveProcess::default(),
            switching: Arc::default(),
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    /// What the big button and the tray's Start / Pause do, from whatever state the app is in.
    pub fn toggle(&self) -> Result<(), String> {
        let (state, reason, installed) = {
            let g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (g.state, g.pause_reason, g.kit_installed)
        };
        match state {
            State::Installing => Ok(()),
            State::Ready | State::Working => {
                stop_worker(self, PauseReason::Manual, None);
                Ok(())
            }
            State::Paused if reason == Some(PauseReason::Gaming) => {
                stop_worker(self, PauseReason::Manual, None);
                Ok(())
            }
            State::Paused | State::Error if installed => {
                start_worker(self.clone(), false).map(drop)
            }
            State::NotInstalled | State::Error | State::Paused => {
                start_install(self.clone()).map(drop)
            }
        }
    }

    pub fn save_settings(&self, patch: SettingsPatch) -> Result<(), String> {
        let name = clean_provider_name(&patch.provider_name);
        if name.is_empty() {
            return Err("Enter a short display name for this PC.".to_string());
        }
        let coordinator_url = validate_coordinator_url(&patch.coordinator_url)?;
        let price_per_step = validate_price(&patch.price_per_step)?;

        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.settings.provider_name = name;
        g.settings.coordinator_url = coordinator_url;
        g.settings.price_per_step = price_per_step;
        g.settings.pause_for_games = patch.pause_for_games;
        g.settings.extra_games = clean_game_list(&patch.extra_games);
        g.settings.resume_delay_secs = patch.resume_delay_secs.clamp(5, 300);
        g.settings.save(&self.paths.settings_file)?;
        g.push_log("Saved settings.");
        Ok(())
    }

    pub fn set_pause_for_games(&self, on: bool) -> Result<(), String> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.settings.pause_for_games = on;
        g.settings.save(&self.paths.settings_file)
    }

    pub fn set_start_with_windows(&self, on: bool) -> Result<(), String> {
        shell::set_start_with_windows(on)?;
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.start_with_windows = on;
        g.push_log(if on {
            "Ekido will start when you sign in to Windows."
        } else {
            "Ekido will no longer start with Windows."
        });
        Ok(())
    }

    /// Links this PC once to the signed-in account using `account.ps1 link --user-id <id>`.
    /// Skips silently if already linked or if `account.ps1` isn't in the installed kit yet.
    pub fn link_device_once(&self, user_id: &str, client: &crate::platform::Client) {
        if self.paths.device_linked_file().is_file() || !self.paths.is_kit_installed() {
            return;
        }
        let body = match earnings::sign_device_link(
            &self.paths.account_script(),
            &self.paths.kit_dir(),
            user_id,
        ) {
            Ok(Some(body)) => body,
            Ok(None) => return,
            Err(err) => {
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.push_log(&format!("Could not link PC: {err}"));
                return;
            }
        };
        match client.link_device(&body) {
            Ok(()) => {
                let _ = std::fs::write(self.paths.device_linked_file(), b"linked\n");
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.device_linked = true;
                g.push_log("Linked this PC to your Ekido account.");
            }
            Err(err) => {
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.push_log(&format!("Could not link PC: {}", err.message));
            }
        }
    }

    pub fn refresh_earnings(&self) {
        if self.paths.is_kit_installed() {
            update_earnings(self);
        }
        self.refresh_bulk();
    }

    pub fn join_bulk(&self, invite: &str) -> Result<(), String> {
        let gpu_name = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gpu
            .as_ref()
            .map(|g| g.name.clone());
        match bulk::join_device(&self.paths.data_dir, invite, gpu_name.as_deref()) {
            Ok((_meta, me)) => {
                let engine_ready = bulk::find_engine_binary().is_some();
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.apply_me(&me);
                g.bulk.engine_ready = engine_ready;
                g.bulk.error = None;
                g.bulk.status = if engine_ready {
                    "Ready for bulk pieces".to_string()
                } else {
                    "Bulk engine not installed".to_string()
                };
                g.push_log("Joined bulk runs on Ekido.");
                Ok(())
            }
            Err(err) => {
                let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.error = Some(err.clone());
                Err(err)
            }
        }
    }

    pub fn set_bulk_paused(&self, paused: bool) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.bulk.paused = paused;
        if paused {
            g.bulk.status = "Paused by you".to_string();
            g.push_log("Paused bulk runs.");
        } else {
            g.bulk.status = if g.bulk.engine_ready {
                "Waiting for a bulk piece".to_string()
            } else {
                "Bulk engine not installed".to_string()
            };
            g.push_log("Resumed bulk runs.");
        }
    }

    pub fn refresh_bulk(&self) {
        let Some(meta) = DeviceMeta::load(&self.paths.data_dir) else {
            return;
        };
        let Ok(identity) = bulk::load_or_create_identity(&self.paths.data_dir) else {
            return;
        };
        let Ok(client) = BulkClient::new(meta.server_url, identity) else {
            return;
        };
        let result = client.me(&meta.device_id);
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(me) => {
                g.bulk.apply_me(&me);
                g.bulk.error = None;
            }
            Err(err) => g.bulk.error = Some(err),
        }
    }
}

pub fn update_earnings(ctx: &AppContext) {
    let result = earnings::fetch_via_kit(&ctx.paths.account_script(), &ctx.paths.kit_dir());
    let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok(summary) => {
            if !summary.kit_update_needed {
                summary.save(&ctx.paths.earnings_cache);
            }
            g.earnings = summary;
        }
        Err(err) => g.earnings.error = Some(err),
    }
}

pub fn start_install(ctx: AppContext) -> Result<Snapshot, String> {
    {
        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.state == State::Installing {
            return Ok(g.snapshot());
        }
        g.state = State::Installing;
        g.error = None;
        g.install_progress = Some(2);
        g.install_stage = Some("Starting download…".to_string());
        g.detail = "Downloading the signed Ekido provider kit…".to_string();
        g.push_log("Starting verified provider kit install.");
    }

    let bg = ctx.clone();
    thread::spawn(move || {
        if let Err(err) = bg
            .paths
            .ensure_dirs()
            .and_then(|()| paths::check_free_space(&bg.paths.data_dir))
        {
            set_error(&bg, &err);
            return;
        }
        let zip_res = kit::download_and_verify(&bg.paths, |pct, label| {
            let mut g = bg.state.lock().unwrap_or_else(|e| e.into_inner());
            g.install_progress = Some(pct);
            g.install_stage = Some(label.to_string());
            g.detail = label.to_string();
        });
        let zip_path = match zip_res {
            Ok(p) => p,
            Err(err) => {
                set_error(&bg, &err);
                return;
            }
        };

        {
            let mut g = bg.state.lock().unwrap_or_else(|e| e.into_inner());
            g.install_progress = Some(35);
            g.install_stage = Some("Unpacking verified files…".to_string());
            g.detail = "Signature verified. Unpacking kit…".to_string();
            g.push_log("Signature verified with built-in Ed25519 key.");
        }

        if let Err(err) = kit::extract_verified_kit(&zip_path, &bg.paths) {
            set_error(&bg, &err);
            return;
        }

        {
            let mut g = bg.state.lock().unwrap_or_else(|e| e.into_inner());
            g.install_progress = Some(45);
            g.install_stage = Some("Setting up Python & GPU libraries…".to_string());
            g.detail = "Running setup.ps1 (first run downloads models, ~1 GB)…".to_string();
            g.push_log("Verified kit unpacked. Running setup.ps1…");
        }

        let log_state = Arc::clone(&bg.state);
        let handle = match process::spawn_ps1(
            &bg.paths.setup_script(),
            &bg.paths.kit_dir(),
            &[],
            move |line| {
                let mut g = log_state.lock().unwrap_or_else(|e| e.into_inner());
                g.push_log(line);
                if let Some((pct, stage)) = parse_setup_progress(line)
                    && g.install_progress.unwrap_or(0) < pct
                {
                    g.install_progress = Some(pct);
                    g.install_stage = Some(stage.to_string());
                    g.detail = stage.to_string();
                }
            },
        ) {
            Ok(h) => h,
            Err(err) => {
                set_error(&bg, &err);
                return;
            }
        };

        bg.process.set(handle);
        loop {
            thread::sleep(Duration::from_millis(500));
            if let Some(code) = bg.process.take_if_exited() {
                let recorded = code == Some(0) && bg.paths.mark_setup_complete().is_ok();
                if recorded && bg.paths.is_kit_installed() {
                    let mut g = bg.state.lock().unwrap_or_else(|e| e.into_inner());
                    g.kit_installed = true;
                    g.state = State::Paused;
                    g.pause_reason = None;
                    g.install_progress = Some(100);
                    g.install_stage = Some("Installed".to_string());
                    g.detail = "Ready to start earning".to_string();
                    g.error = None;
                    g.push_log("Setup complete.");
                } else {
                    let msg = {
                        let g = bg.state.lock().unwrap_or_else(|e| e.into_inner());
                        exit_error(
                            "Setup did not finish",
                            code,
                            "Check the activity log for details.",
                            &g.logs,
                        )
                    };
                    set_error(&bg, &msg);
                }
                break;
            }
        }
    });

    Ok(ctx
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot())
}

pub fn start_worker(ctx: AppContext, auto_resumed: bool) -> Result<Snapshot, String> {
    let _switching = ctx.switching.lock().unwrap_or_else(|e| e.into_inner());
    let args = {
        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        // The user may have paused while the game watcher was deciding to resume.
        if auto_resumed && !g.want_running {
            return Ok(g.snapshot());
        }
        if !ctx.paths.is_kit_installed() {
            g.kit_installed = false;
            g.state = State::NotInstalled;
            return Err("Install the provider kit first.".to_string());
        }
        if g.state == State::Installing {
            return Err("Setup is still running.".to_string());
        }
        if ctx.process.is_running() {
            return Ok(g.snapshot());
        }
        if g.settings.pause_for_games
            && let Some(game) = games::find_running_game(&g.settings.extra_games)
        {
            g.want_running = true;
            g.state = State::Paused;
            g.pause_reason = Some(PauseReason::Gaming);
            g.active_game = Some(game.clone());
            g.game_last_seen_unix = Some(now_unix());
            g.detail = format!("Paused while playing {game}");
            g.push_log(&format!("Waiting to start — {game} is using the GPU."));
            return Ok(g.snapshot());
        }
        g.want_running = true;
        g.error = None;
        g.pause_reason = None;
        g.active_game = None;
        g.state = State::Ready;
        g.detail = if auto_resumed {
            "Game closed — reconnecting…".to_string()
        } else {
            "Connecting to the test network…".to_string()
        };
        g.push_log(if auto_resumed {
            "Game ended. Resuming Ekido provider agent."
        } else {
            "Starting Ekido provider agent."
        });

        let workdir = ctx.paths.workdir();
        let _ = std::fs::create_dir_all(&workdir);
        vec![
            "--coordinator".to_string(),
            g.settings.coordinator_url.clone(),
            "--name".to_string(),
            g.settings.provider_name.clone(),
            "--price".to_string(),
            g.settings.price_per_step.clone(),
            "--workdir".to_string(),
            workdir.to_string_lossy().to_string(),
        ]
    };

    let state_ref = Arc::clone(&ctx.state);
    let settings_file = ctx.paths.settings_file.clone();
    let handle = process::spawn_ps1(
        &ctx.paths.join_script(),
        &ctx.paths.kit_dir(),
        &args,
        move |line| {
            let mut g = state_ref.lock().unwrap_or_else(|e| e.into_inner());
            g.push_log(line);
            if line.contains("Wallet ")
                && let Some(addr) = extract_wallet_address(line)
                && g.settings.wallet_address.as_deref() != Some(addr.as_str())
            {
                g.settings.wallet_address = Some(addr);
                let _ = g.settings.save(&settings_file);
            }
            if (g.state == State::Ready || g.state == State::Working)
                && let Some((next_state, detail)) = classify_agent_line(line)
            {
                g.state = next_state;
                g.detail = detail.to_string();
            }
        },
    )
    .inspect_err(|err| set_error(&ctx, err))?;

    ctx.process.set(handle);
    Ok(ctx
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot())
}

pub fn stop_worker(ctx: &AppContext, reason: PauseReason, game: Option<String>) -> Snapshot {
    let _switching = ctx.switching.lock().unwrap_or_else(|e| e.into_inner());
    let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    // Pausing must not kill a running setup, and a game must not override the user's own Pause.
    if g.state == State::Installing || (reason == PauseReason::Gaming && !g.want_running) {
        return g.snapshot();
    }
    match reason {
        PauseReason::Manual => {
            g.want_running = false;
            g.active_game = None;
            g.detail = "Paused by you".to_string();
            g.push_log("Paused. Stopping this app's provider process.");
        }
        PauseReason::Gaming => {
            g.active_game = game.clone();
            let label = game.as_deref().unwrap_or("a game");
            g.detail = format!("Paused while playing {label}");
            g.push_log(&format!("Detected {label} — freeing the GPU."));
        }
    }
    if g.kit_installed {
        g.state = State::Paused;
        g.pause_reason = Some(reason);
    }
    let snap = g.snapshot();
    drop(g);
    ctx.process.stop();
    snap
}

fn set_error(ctx: &AppContext, message: &str) {
    let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    g.state = State::Error;
    g.error = Some(message.to_string());
    g.detail = "Something went wrong".to_string();
    g.install_progress = None;
    g.want_running = false;
    g.push_log(&format!("Error: {message}"));
}

fn parse_setup_progress(line: &str) -> Option<(u8, &'static str)> {
    let l = line.to_ascii_lowercase();
    if l.contains("nvidia gpu found") || l.contains("no nvidia gpu found") {
        Some((55, "Installing PyTorch…"))
    } else if l.contains("installing the kit's requirements") || l.contains("-r requirements.txt") {
        Some((70, "Installing kit dependencies…"))
    } else if l.contains("downloading the models") {
        Some((82, "Downloading starter models (~1 GB)…"))
    } else if l.contains("setup done") || l.contains("ready on ") {
        Some((98, "Finishing setup…"))
    } else {
        None
    }
}

fn classify_agent_line(line: &str) -> Option<(State, &'static str)> {
    let l = line.to_ascii_lowercase();
    if l.contains("stopping run")
        || l.contains("connected as provider")
        || l.contains("leave this running")
    {
        Some((State::Ready, "Ready and waiting for a job"))
    } else if l.contains("connection lost") {
        Some((State::Ready, "Connection lost — retrying…"))
    } else {
        None
    }
}

pub fn spawn_supervisor(ctx: AppContext) {
    // Earnings thread: polls `account.ps1 earnings` at most once a minute (per Piyush's rule).
    let earnings_ctx = ctx.clone();
    thread::spawn(move || {
        loop {
            let installed = earnings_ctx
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .kit_installed;
            if installed {
                update_earnings(&earnings_ctx);
            }
            thread::sleep(Duration::from_secs(60));
        }
    });

    // GPU telemetry thread: its own thread so `nvidia-smi` can never slow down game detection.
    let gpu_ctx = ctx.clone();
    thread::spawn(move || {
        loop {
            let info = gpu::probe_gpu();
            {
                let mut g = gpu_ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.gpu = info;
            }
            thread::sleep(Duration::from_secs(4));
        }
    });

    let bulk_ctx = ctx.clone();
    thread::spawn(move || bulk_loop(bulk_ctx));

    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(2));
            check_worker_exit(&ctx);
            show_training(&ctx);
            watch_games(&ctx);
        }
    });
}

/// Checks priority rules for bulk runs: training > games > manual pause > GPU heat > battery.
fn bulk_block_reason(
    ctx: &AppContext,
) -> Option<(&'static str, ekido_devices_core::messages::ReleaseReason)> {
    use ekido_devices_core::messages::ReleaseReason;

    let (bulk_paused, manual_paused, training_working, pause_for_games, extra_games, gpu_temp) = {
        let g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.bulk.paused,
            g.state == State::Paused && g.pause_reason == Some(PauseReason::Manual),
            g.state == State::Working,
            g.settings.pause_for_games,
            g.settings.extra_games.clone(),
            g.gpu.as_ref().map(|gpu| gpu.temp_c),
        )
    };
    if bulk_paused || manual_paused {
        return Some(("Paused by you", ReleaseReason::Paused));
    }
    if training_working || paths::has_live_run(&ctx.paths.workdir()) {
        return Some(("Paused — training comes first", ReleaseReason::Paused));
    }
    if pause_for_games && games::find_running_game(&extra_games).is_some() {
        return Some(("Paused — game running", ReleaseReason::Paused));
    }
    if gpu_temp.is_some_and(|t| t >= bulk::GPU_TOO_WARM_C) {
        return Some(("Paused — GPU warm", ReleaseReason::Warm));
    }
    let cond = bulk::current_condition();
    if !cond.charging {
        return Some(("Paused — unplugged", ReleaseReason::Unplugged));
    }
    None
}

fn bulk_loop(ctx: AppContext) {
    let mut backoff_secs: u64 = 0;
    let mut last_me_poll: u64 = 0;
    let mut cached_client: Option<(String, String, BulkClient)> = None;

    loop {
        let Some(meta) = DeviceMeta::load(&ctx.paths.data_dir) else {
            thread::sleep(Duration::from_secs(3));
            continue;
        };
        let needs_rebuild = cached_client
            .as_ref()
            .is_none_or(|(id, url, _)| id != &meta.device_id || url != &meta.server_url);
        if needs_rebuild {
            let built = bulk::load_or_create_identity(&ctx.paths.data_dir)
                .and_then(|id| BulkClient::new(meta.server_url.clone(), id));
            match built {
                Ok(client) => {
                    cached_client = Some((meta.device_id.clone(), meta.server_url.clone(), client))
                }
                Err(err) => {
                    let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    g.bulk.error = Some(err);
                    drop(g);
                    thread::sleep(Duration::from_secs(10));
                    continue;
                }
            }
        }
        let client = &cached_client.as_ref().expect("client just built").2;

        // Poll bulk earnings at most once a minute even if engine isn't installed yet.
        let now = now_unix();
        if now.saturating_sub(last_me_poll) >= 60 {
            last_me_poll = now;
            if let Ok(me) = client.me(&meta.device_id) {
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.apply_me(&me);
            }
        }

        let Some(engine_bin) = bulk::find_engine_binary() else {
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.engine_ready = false;
            g.bulk.active_label = None;
            g.bulk.status = "Bulk engine not installed".to_string();
            drop(g);
            thread::sleep(Duration::from_secs(5));
            continue;
        };

        {
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.engine_ready = true;
        }

        if let Some((msg, _)) = bulk_block_reason(&ctx) {
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.active_label = None;
            g.bulk.status = msg.to_string();
            drop(g);
            thread::sleep(Duration::from_secs(2));
            continue;
        }

        let cond = bulk::current_condition();
        let models = bulk::list_cached_models(&ctx.paths.data_dir);
        let piece = match client.lease(&meta.device_id, cond.clone(), models, Vec::new()) {
            Ok(LeaseOutcome::Piece(p)) => {
                backoff_secs = 0;
                p
            }
            Ok(LeaseOutcome::Empty) => {
                backoff_secs = bulk::next_backoff_secs(backoff_secs);
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.status = "Waiting for a bulk piece".to_string();
                g.bulk.error = None;
                drop(g);
                sleep_interruptible(&ctx, backoff_secs);
                continue;
            }
            Ok(LeaseOutcome::RetryAfter(wait)) => {
                sleep_interruptible(&ctx, wait);
                continue;
            }
            Ok(LeaseOutcome::NotAllowed(msg)) => {
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.status = msg;
                drop(g);
                sleep_interruptible(&ctx, bulk::BACKOFF_MIN_SECS);
                continue;
            }
            Err(err) => {
                backoff_secs = bulk::next_backoff_secs(backoff_secs);
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.error = Some(err);
                drop(g);
                sleep_interruptible(&ctx, backoff_secs);
                continue;
            }
        };

        // Never leak customer text; only show the server's safe piece label.
        {
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.active_label = Some(piece.label.clone());
            g.bulk.status = format!("Checking model for {}", piece.label);
            g.bulk.error = None;
        }

        let model_path = match bulk::ensure_verified_model(&ctx.paths.data_dir, &piece.model) {
            Ok(path) => path,
            Err(err) => {
                let _ = client.release_piece(
                    &meta.device_id,
                    &piece.piece_id,
                    piece.lease,
                    ekido_devices_core::messages::ReleaseReason::Error,
                );
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.error = Some(err);
                g.bulk.status = "Model check failed — piece returned".to_string();
                drop(g);
                sleep_interruptible(&ctx, bulk::BACKOFF_MIN_SECS);
                continue;
            }
        };

        // Check priority rules once more before starting inference.
        if let Some((msg, reason)) = bulk_block_reason(&ctx) {
            let _ = client.release_piece(&meta.device_id, &piece.piece_id, piece.lease, reason);
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.active_label = None;
            g.bulk.status = msg.to_string();
            continue;
        }

        {
            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            g.bulk.status = format!("Answering: {}", piece.label);
        }

        let result = bulk::run_engine(&engine_bin, &model_path, &piece, || {
            bulk_block_reason(&ctx).map(|(_, reason)| reason)
        });
        match result {
            Ok((answers, milliseconds)) => {
                let done_cond = bulk::current_condition();
                let body = ekido_devices_core::messages::PieceResult {
                    lease: piece.lease,
                    answers,
                    milliseconds,
                    condition: done_cond,
                };
                match client.submit_result(&meta.device_id, &piece.piece_id, &body) {
                    Ok(()) => {
                        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                        g.bulk.active_label = None;
                        g.bulk.error = None;
                        g.bulk.status = "Piece sent — checking earnings".to_string();
                        g.push_log(&format!("Finished bulk piece: {}", piece.label));
                        drop(g);
                        if let Ok(me) = client.me(&meta.device_id) {
                            last_me_poll = now_unix();
                            let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                            g.bulk.apply_me(&me);
                        }
                    }
                    Err(err) => {
                        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                        g.bulk.active_label = None;
                        g.bulk.error = Some(err);
                    }
                }
            }
            Err(EngineAbort::Released(reason)) => {
                let _ = client.release_piece(&meta.device_id, &piece.piece_id, piece.lease, reason);
                let msg = bulk_block_reason(&ctx)
                    .map(|(m, _)| m)
                    .unwrap_or("Paused — piece returned");
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.status = msg.to_string();
                g.push_log(&format!("Returned bulk piece ({msg})."));
            }
            Err(EngineAbort::Failed(err)) => {
                let _ = client.release_piece(
                    &meta.device_id,
                    &piece.piece_id,
                    piece.lease,
                    ekido_devices_core::messages::ReleaseReason::Error,
                );
                let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                g.bulk.active_label = None;
                g.bulk.error = Some(err);
                g.bulk.status = "Piece failed — returned to server".to_string();
                drop(g);
                sleep_interruptible(&ctx, bulk::BACKOFF_MIN_SECS);
            }
        }
    }
}

fn sleep_interruptible(ctx: &AppContext, secs: u64) {
    for _ in 0..secs {
        if bulk_block_reason(ctx).is_some() {
            return;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Reports a `join.ps1` that stopped without being asked to.
fn check_worker_exit(ctx: &AppContext) {
    let _switching = ctx.switching.lock().unwrap_or_else(|e| e.into_inner());
    if ctx.state.lock().unwrap_or_else(|e| e.into_inner()).state == State::Installing {
        return;
    }
    if let Some(code) = ctx.process.take_if_exited() {
        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.want_running && g.pause_reason != Some(PauseReason::Gaming) {
            g.state = State::Error;
            g.want_running = false;
            g.error = Some(exit_error(
                "The provider agent stopped",
                code,
                "Press Retry to reconnect.",
                &g.logs,
            ));
            g.detail = "Stopped unexpectedly".to_string();
        }
    }
}

/// Switches between Ready and Working from the run's files.
fn show_training(ctx: &AppContext) {
    let training = paths::has_live_run(&ctx.paths.workdir());
    let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if training && g.state == State::Ready {
        g.state = State::Working;
        g.detail = "Training a job on your GPU".to_string();
    } else if !training && g.state == State::Working {
        g.state = State::Ready;
        g.detail = "Ready and waiting for a job".to_string();
    }
}

/// Pauses when a game starts and resumes a while after it closes.
fn watch_games(ctx: &AppContext) {
    let (enabled, extra_games) = {
        let g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (g.settings.pause_for_games, g.settings.extra_games.clone())
    };
    let game = enabled
        .then(|| games::find_running_game(&extra_games))
        .flatten();

    let (state, reason, want_running, delay, last_seen) = {
        let mut g = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if game.is_some() {
            g.game_last_seen_unix = Some(now_unix());
        }
        (
            g.state,
            g.pause_reason,
            g.want_running,
            g.settings.resume_delay_secs,
            g.game_last_seen_unix,
        )
    };

    if let Some(game) = game {
        if matches!(state, State::Ready | State::Working) {
            stop_worker(ctx, PauseReason::Gaming, Some(game));
        }
    } else if state == State::Paused && reason == Some(PauseReason::Gaming) && want_running {
        let quiet_for = last_seen.map_or(delay, |t| now_unix().saturating_sub(t));
        // Switching the setting off while paused for a game resumes at once.
        if !enabled || quiet_for >= delay {
            let _ = start_worker(ctx.clone(), true);
        }
    }
}

/// Picks the last meaningful error line from the redacted log buffer so failures aren't just an exit code.
fn last_error_line(logs: &VecDeque<String>) -> Option<&str> {
    const MARKERS: &[&str] = &[
        "error",
        "refused",
        "failed",
        "exception",
        "traceback",
        "name_taken",
        "couldn't",
        "cannot",
        "not found",
        "throw",
    ];
    let useful = |line: &String| {
        let trimmed = line.trim();
        !trimmed.is_empty()
            && !trimmed.starts_with("Error: ")
            && !trimmed.starts_with("+ CategoryInfo")
            && !trimmed.starts_with("+ FullyQualifiedErrorId")
            && !trimmed.starts_with("At line:")
            && !trimmed.starts_with("~~~")
            && !trimmed.chars().all(|c| c == '~' || c == '^' || c == ' ')
    };
    logs.iter()
        .rev()
        .filter(|line| useful(line))
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            MARKERS.iter().any(|m| lower.contains(m))
        })
        .or_else(|| logs.iter().rev().find(|line| useful(line)))
        .map(|s| s.trim())
}

fn exit_error(prefix: &str, code: Option<i32>, suffix: &str, logs: &VecDeque<String>) -> String {
    let code_text = code.map_or_else(|| "unknown".to_string(), |c| c.to_string());
    match last_error_line(logs) {
        Some(line) => {
            let sep = if line.ends_with(['.', '!', '?']) {
                " "
            } else {
                ". "
            };
            format!("{prefix} (exit code {code_text}): {line}{sep}{suffix}")
        }
        None => format!("{prefix} (exit code {code_text}). {suffix}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_error_prefers_last_error_line_over_trailing_noise() {
        let mut logs = VecDeque::new();
        logs.push_back(
            "The coordinator refused to sign this provider up (409): NAME_TAKEN".to_string(),
        );
        logs.push_back("At line:1 char:1".to_string());
        logs.push_back("+ ~~~~~".to_string());
        logs.push_back(
            "+ CategoryInfo          : NotSpecified: (:) [], RemoteException".to_string(),
        );
        logs.push_back("+ FullyQualifiedErrorId : NativeCommandError".to_string());
        logs.push_back("Closing.".to_string());
        let msg = exit_error(
            "The provider agent stopped",
            Some(1),
            "Press Retry to reconnect.",
            &logs,
        );
        assert_eq!(
            msg,
            "The provider agent stopped (exit code 1): The coordinator refused to sign this provider up (409): NAME_TAKEN. Press Retry to reconnect."
        );
    }

    #[test]
    fn exit_error_falls_back_when_logs_are_empty() {
        let logs = VecDeque::new();
        let msg = exit_error(
            "Setup did not finish",
            Some(2),
            "Check the activity log for details.",
            &logs,
        );
        assert_eq!(
            msg,
            "Setup did not finish (exit code 2). Check the activity log for details."
        );
    }
}
