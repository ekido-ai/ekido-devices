//! Ekido Devices service: hands small pieces of a bulk run to phones and takes back the answers.
//! The phone's side is in `docs/api/devices-v1.md`, our own side in `docs/api/internal-v1.md`.
//!
//! Settings: `EKIDO_DEVICES_ADDR` (127.0.0.1:8030), `DATABASE_URL`, `EKIDO_DEVICES_INTERNAL_TOKEN` (32 characters or more) and
//! `EKIDO_DEVICES_SAMPLES` (a file with one SHA-256 per line: the prompts that may go to phones). Logs are JSON lines.

mod agree;
mod api;
mod error;
mod store;
#[cfg(test)]
mod tests;

use std::{collections::HashSet, error::Error};

use actix_web::{web, App, HttpServer};
use tracing_subscriber::EnvFilter;

fn setting(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}

fn samples(text: &str) -> HashSet<String> {
    text.lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .filter(|line| line.len() == 64)
        .collect()
}

#[actix_web::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let addr = std::env::var("EKIDO_DEVICES_ADDR").unwrap_or_else(|_| "127.0.0.1:8030".to_string());
    let token = setting("EKIDO_DEVICES_INTERNAL_TOKEN")?;
    if token.len() < 32 {
        return Err("EKIDO_DEVICES_INTERNAL_TOKEN needs 32 characters or more".into());
    }
    let samples = samples(&std::fs::read_to_string(setting("EKIDO_DEVICES_SAMPLES")?)?);
    let store = store::Store::new(&setting("DATABASE_URL")?)?;
    store.migrate().await?;
    tracing::info!(%addr, samples = samples.len(), version = env!("CARGO_PKG_VERSION"), "devices service starting");
    let state = web::Data::new(api::State {
        store,
        token,
        samples,
    });
    HttpServer::new(move || App::new().app_data(state.clone()).configure(api::routes))
        .bind(addr)?
        .run()
        .await?;
    Ok(())
}
