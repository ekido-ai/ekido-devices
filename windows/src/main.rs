#![windows_subsystem = "windows"]
//! Ekido for Windows: installs the signed provider kit, joins the test network with one button,
//! pauses automatically when a game starts, and shows test-money earnings in rupees.
//! Signing in, the assistant, training and models work in the app too.

mod account;
mod bulk;
mod config;
mod core;
mod earnings;
mod games;
mod gpu;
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
mod theme;
mod ui;

fn main() {
    // Handle emailed `ekido://` sign-in links before claiming the single instance so an already-open
    // window picks the token up as soon as it wakes.
    if let Ok(paths) = paths::AppPaths::resolve()
        && let Some(arg) = std::env::args().nth(1)
        && arg.starts_with("ekido://")
    {
        shell::save_pending_link(&paths.data_dir, &arg);
    }

    // A second copy would run a second agent with the same wallet: show the first one instead.
    let Some(_only_copy) = shell::claim_single_instance() else {
        return;
    };
    shell::register_url_scheme();
    let ctx = core::AppContext::load().expect("could not find app data directory");
    let crash_log = ctx.paths.data_dir.join("crash.log");
    std::panic::set_hook(Box::new(move |panic| {
        let loc = panic
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        let _ = std::fs::write(
            &crash_log,
            format!("Ekido hit an unexpected error at {loc}.\n"),
        );
    }));
    core::spawn_supervisor(ctx.clone());
    shell::start_tray(ctx.clone());
    ui::run(ctx);
}
