//! The routes. Phones use `/v1` and sign every request; our own Platform uses `/internal` with a shared token.

use std::collections::HashSet;

use actix_web::{web, HttpRequest, HttpResponse};
use ekido_devices_core::{
    files::sha256_hex,
    messages::{Join, Joined, LeaseRequest, PieceResult},
    signing::{
        parse_public_key, verify, Refused, Signed, HEADER_DEVICE, HEADER_NONCE, HEADER_SIGNATURE,
        HEADER_TIME,
    },
};
use serde::{de::DeserializeOwned, Deserialize};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    error::ApiError,
    store::{NewRun, Store, MOST_PIECES},
};

const MAX_ROWS: usize = 5000;
const MAX_PROMPT_BYTES: usize = 8 * 1024;
const MAX_TOKENS: u32 = 512;
const INVITE_HOURS: i32 = 72;

type Answer = Result<HttpResponse, ApiError>;

pub struct State {
    pub store: Store,
    pub token: String,
    /// SHA-256 of every prompt that may go to a phone. A phone's owner can read what it is given, so only our own sample rows are here.
    pub samples: HashSet<String>,
}

pub fn routes(cfg: &mut web::ServiceConfig) {
    cfg.route("/healthz", web::get().to(healthz))
        .route("/readyz", web::get().to(readyz))
        .service(
            web::scope("/v1")
                .app_data(web::PayloadConfig::new(1024 * 1024))
                .route("/devices/join", web::post().to(join))
                .route("/devices/me", web::get().to(me))
                .route("/work/lease", web::post().to(lease))
                .route("/work/{piece}/result", web::post().to(result))
                .route("/work/{piece}/release", web::post().to(release)),
        )
        .service(
            web::scope("/internal")
                .app_data(web::PayloadConfig::new(MAX_ROWS * MAX_PROMPT_BYTES))
                .route("/invites", web::post().to(invite))
                .route("/devices", web::get().to(devices))
                .route("/devices/{id}", web::get().to(one_device))
                .route("/devices/{id}/block", web::post().to(block))
                .route("/runs", web::post().to(add_run))
                .route("/runs/{id}", web::get().to(run))
                .route("/runs/{id}/answers", web::get().to(answers))
                .route("/runs/{id}/proof", web::get().to(proof))
                .route("/runs/{id}/cancel", web::post().to(cancel)),
        )
        .default_service(web::to(|| async { Answer::Err(ApiError::not_found()) }));
}

async fn healthz() -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({"ok": true, "service": "devices"}))
}

async fn readyz(state: web::Data<State>) -> Answer {
    state.store.ready().await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"ok": true})))
}

// -------------------------------------------------------------------- phones

fn bad_signature() -> ApiError {
    ApiError::new(
        401,
        "BAD_SIGNATURE",
        "Sign the request with this device's key, and check the clock.",
    )
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> Result<&'a str, ApiError> {
    req.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(bad_signature)
}

fn check_signature(req: &HttpRequest, body: &[u8], key: &str) -> Result<Signed, ApiError> {
    let signed = Signed {
        time: header(req, HEADER_TIME)?
            .parse()
            .map_err(|_| bad_signature())?,
        nonce: header(req, HEADER_NONCE)?.to_ascii_lowercase(),
        signature: header(req, HEADER_SIGNATURE)?.to_string(),
    };
    // The query is not signed, so nothing may be in it.
    if !req.query_string().is_empty() {
        return Err(bad_signature());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    verify(key, req.method().as_str(), req.path(), &signed, body, now)
        .map_err(|_: Refused| bad_signature())?;
    Ok(signed)
}

/// The device that made this request, once it is proven.
async fn signed_in(req: &HttpRequest, body: &[u8], store: &Store) -> Result<Uuid, ApiError> {
    Ok(proven(req, body, store).await?.0)
}

/// The same, with the signature, for a request that is kept as evidence.
async fn proven(req: &HttpRequest, body: &[u8], store: &Store) -> Result<(Uuid, Signed), ApiError> {
    let id = Uuid::parse_str(header(req, HEADER_DEVICE)?).map_err(|_| bad_signature())?;
    let (key, blocked) = store.device(id).await?.ok_or_else(bad_signature)?;
    let signed = check_signature(req, body, &key)?;
    if !store.first_time(id, &signed.nonce).await? {
        return Err(bad_signature());
    }
    if blocked {
        return Err(ApiError::new(
            403,
            "DEVICE_BLOCKED",
            "This device can't take part any more.",
        ));
    }
    Ok((id, signed))
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    // serde's message can repeat what was sent, so it isn't passed on.
    serde_json::from_slice(body).map_err(|_| {
        ApiError::new(
            422,
            "REQUEST_INVALID",
            "The request doesn't have the right fields.",
        )
    })
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_line(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

async fn join(req: HttpRequest, body: web::Bytes, state: web::Data<State>) -> Answer {
    let join: Join = parse(&body)?;
    if header(&req, HEADER_DEVICE)? != "new" || parse_public_key(&join.public_key).is_err() {
        return Err(bad_signature());
    }
    check_signature(&req, &body, &join.public_key)?;
    if !is_line(&join.app_version, 40) || !is_line(&join.hardware, 120) {
        return Err(ApiError::new(
            422,
            "REQUEST_INVALID",
            "Send the app's version and the device's name.",
        ));
    }
    let id = state.store.join(&join).await?;
    Ok(HttpResponse::Created().json(Joined {
        device_id: id.to_string(),
    }))
}

async fn me(req: HttpRequest, body: web::Bytes, state: web::Data<State>) -> Answer {
    let device = signed_in(&req, &body, &state.store).await?;
    Ok(HttpResponse::Ok().json(state.store.me(device).await?))
}

async fn lease(req: HttpRequest, body: web::Bytes, state: web::Data<State>) -> Answer {
    let device = signed_in(&req, &body, &state.store).await?;
    let ask: LeaseRequest = parse(&body)?;
    // Only a PC may have no battery: a phone that hides its heat gets no work.
    if !ask.condition.has_battery_readings() && !state.store.is_pc(device).await? {
        return Err(ApiError::new(
            422,
            "REQUEST_INVALID",
            "Send the battery's charge and temperature.",
        ));
    }
    if !ask.condition.may_work() {
        return Err(ApiError::new(
            409,
            "NOT_ALLOWED_NOW",
            "Work starts when the device is charging, on Wi-Fi and cool.",
        ));
    }
    if ask.models.len() > 32 || !ask.models.iter().all(|m| is_sha256(m)) {
        return Err(ApiError::new(
            422,
            "REQUEST_INVALID",
            "List the models by their SHA-256.",
        ));
    }
    let held: Vec<Uuid> = ask.held.iter().filter_map(|id| id.parse().ok()).collect();
    if ask.held.len() > MOST_PIECES || held.len() != ask.held.len() {
        return Err(ApiError::new(
            422,
            "REQUEST_INVALID",
            "Name the pieces you hold, at most 16.",
        ));
    }
    Ok(match state.store.lease(device, &ask.models, &held).await? {
        Some(piece) => HttpResponse::Ok().json(piece),
        None => HttpResponse::NoContent().finish(),
    })
}

async fn result(
    req: HttpRequest,
    body: web::Bytes,
    piece: web::Path<Uuid>,
    state: web::Data<State>,
) -> Answer {
    let (device, signed) = proven(&req, &body, &state.store).await?;
    let answers: PieceResult = parse(&body)?;
    let text = std::str::from_utf8(&body)
        .map_err(|_| ApiError::new(422, "REQUEST_INVALID", "The request isn't valid UTF-8."))?;
    state
        .store
        .finish(device, *piece, &answers, text, &signed)
        .await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"accepted": true})))
}

async fn release(
    req: HttpRequest,
    body: web::Bytes,
    piece: web::Path<Uuid>,
    state: web::Data<State>,
) -> Answer {
    let device = signed_in(&req, &body, &state.store).await?;
    state.store.release(device, *piece, &parse(&body)?).await?;
    Ok(HttpResponse::NoContent().finish())
}

// -------------------------------------------------------------------- our own Platform

/// A wrong token looks like a route that doesn't exist, as in the Platform's own internal routes.
fn internal(req: &HttpRequest, state: &State) -> Result<(), ApiError> {
    let given = req
        .headers()
        .get("X-Internal-Token")
        .map_or(&b""[..], |v| v.as_bytes());
    if state.token.len() >= 32 && bool::from(given.ct_eq(state.token.as_bytes())) {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

async fn invite(req: HttpRequest, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    let code = state.store.invite(INVITE_HOURS).await?;
    Ok(HttpResponse::Created()
        .json(serde_json::json!({"invite": code, "expires_in_hours": INVITE_HOURS})))
}

async fn devices(req: HttpRequest, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    Ok(HttpResponse::Ok().json(serde_json::json!({"devices": state.store.devices().await?})))
}

async fn one_device(req: HttpRequest, id: web::Path<Uuid>, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    Ok(HttpResponse::Ok().json(state.store.one(*id).await?))
}

async fn block(req: HttpRequest, id: web::Path<Uuid>, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    state.store.block(*id).await?;
    Ok(HttpResponse::NoContent().finish())
}

async fn add_run(req: HttpRequest, body: web::Bytes, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    let run: NewRun = parse(&body)?;
    let invalid = |detail: &str| Err(ApiError::new(422, "RUN_INVALID", detail));
    if run.prompts.is_empty() || run.prompts.len() > MAX_ROWS {
        return invalid("Send 1 to 5,000 rows.");
    }
    if !(1..=MAX_TOKENS).contains(&run.max_tokens) || !is_line(&run.label, 80) {
        return invalid("max_tokens is 1 to 512, and the label is one short line.");
    }
    if !is_sha256(&run.model.sha256)
        || run.model.bytes == 0
        || !run.model.url.starts_with("https://")
    {
        return invalid("The model needs its SHA-256, its size and an https address.");
    }
    if run.prompts.iter().any(|p| {
        p.len() > MAX_PROMPT_BYTES
            || p.contains('\0')
            || !state.samples.contains(&sha256_hex(p.as_bytes()))
    }) {
        return Err(ApiError::new(
            422,
            "NOT_SAMPLE_DATA",
            "Phones only get rows from our own sample datasets.",
        ));
    }
    state.store.add_run(&run).await?;
    Ok(HttpResponse::Ok().json(state.store.run(run.run_id).await?))
}

async fn run(req: HttpRequest, id: web::Path<Uuid>, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    Ok(HttpResponse::Ok().json(state.store.run(*id).await?))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<u32>,
}

async fn answers(
    req: HttpRequest,
    id: web::Path<Uuid>,
    query: web::Query<Limit>,
    state: web::Data<State>,
) -> Answer {
    internal(&req, &state)?;
    let limit = query.limit.unwrap_or(MAX_ROWS as u32).min(MAX_ROWS as u32);
    let rows: Vec<_> = state
        .store
        .answers(*id, limit.into())
        .await?
        .into_iter()
        .map(|(index, answer)| serde_json::json!({"index": index, "answer": answer}))
        .collect();
    Ok(HttpResponse::Ok().json(serde_json::json!({"answers": rows})))
}

async fn proof(req: HttpRequest, id: web::Path<Uuid>, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    Ok(HttpResponse::Ok().json(state.store.proof(*id).await?))
}

async fn cancel(req: HttpRequest, id: web::Path<Uuid>, state: web::Data<State>) -> Answer {
    internal(&req, &state)?;
    state.store.cancel(*id).await?;
    Ok(HttpResponse::Ok().json(state.store.run(*id).await?))
}
