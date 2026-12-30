#![windows_subsystem = "windows"]
//! Ekido for Windows: installs the signed provider kit, joins the test network with one button,
//! pauses automatically when a game starts, and shows test-money earnings.
//! Signing in, the assistant, training and models work in the app too.

mod account;
mod config;
mod core;
mod earnings;
mod games;
mod i18n;
mod input;
mod kit;
mod pages;
mod paths;
mod pay;
mod pii;
mod platform;
mod process;
mod shell;
mod state;
mod ui;

fn main() {
    // A second copy would run a second agent with the same wallet: show the first one instead.
    let Some(_only_copy) = shell::claim_single_instance() else {
        return;
    };
    let ctx = core::AppContext::load().expect("could not find app data directory");
    let crash_log = ctx.paths.data_dir.join("crash.log");
    std::panic::set_hook(Box::new(move |panic| {
        let _ = std::fs::write(&crash_log, panic.to_string());
    }));
    core::spawn_supervisor(ctx.clone());
    shell::start_tray(ctx.clone());
    ui::run(ctx);
}
