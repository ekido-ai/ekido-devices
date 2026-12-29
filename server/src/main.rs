//! Ekido Devices service. Today it only says that it is up; the routes in `docs/api/devices-v1.md` come next.
//!
//! Listens on 127.0.0.1:8030 by default (`EKIDO_DEVICES_ADDR`). Logs are JSON lines.

use actix_web::{web, App, HttpResponse, HttpServer};
use tracing_subscriber::EnvFilter;

async fn healthz() -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({"ok": true, "service": "devices"}))
}

fn routes(cfg: &mut web::ServiceConfig) {
    cfg.route("/healthz", web::get().to(healthz));
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let addr = std::env::var("EKIDO_DEVICES_ADDR").unwrap_or_else(|_| "127.0.0.1:8030".to_string());
    tracing::info!(%addr, version = env!("CARGO_PKG_VERSION"), "devices service starting");
    HttpServer::new(|| App::new().configure(routes))
        .bind(addr)?
        .run()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test;

    #[actix_web::test]
    async fn it_says_it_is_up() {
        let app = test::init_service(App::new().configure(routes)).await;
        let answer =
            test::call_service(&app, test::TestRequest::get().uri("/healthz").to_request()).await;
        assert!(answer.status().is_success());
    }
}
