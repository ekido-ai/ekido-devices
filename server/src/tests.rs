//! The whole service over HTTP, against a real Postgres. Set `EKIDO_DEVICES_TEST_DATABASE_URL`: each test gets a schema of its own.
//! Without it these tests do nothing on a laptop, and fail in CI.

use std::time::{SystemTime, UNIX_EPOCH};

use actix_http::Request;
use actix_web::{
    body::MessageBody,
    dev::{Service, ServiceResponse},
    test, web, App, Error,
};
use ekido_devices_core::{
    files::sha256_hex,
    proof::{terms_hash, verdict_hash, Receipt},
    signing::{Identity, Signed},
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    api::{routes, State},
    store::Store,
};

const TOKEN: &str = "test-token-test-token-test-token-";

async fn store() -> Option<Store> {
    let Ok(url) = std::env::var("EKIDO_DEVICES_TEST_DATABASE_URL") else {
        assert!(
            std::env::var("CI").is_err(),
            "CI must run the database tests"
        );
        eprintln!("skipped: no EKIDO_DEVICES_TEST_DATABASE_URL");
        return None;
    };
    let schema = format!("t{}", Uuid::new_v4().simple());
    let admin = Store::new(&url).unwrap();
    let client = admin.pool.get().await.unwrap();
    client
        .batch_execute(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let store = Store::new(&format!("{url}?options=-csearch_path%3D{schema}")).unwrap();
    store.migrate().await.unwrap();
    store
        .migrate()
        .await
        .expect("a second start changes nothing");
    Some(store)
}

fn prompts(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("sample row {i}")).collect()
}

/// A running service with 100 sample rows allowed.
macro_rules! service {
    () => {{
        let Some(store) = store().await else { return };
        let samples = prompts(100)
            .iter()
            .map(|p| sha256_hex(p.as_bytes()))
            .collect();
        let state = web::Data::new(State {
            store: store.clone(),
            token: TOKEN.into(),
            samples,
        });
        let app = test::init_service(App::new().app_data(state).configure(routes)).await;
        (app, store)
    }};
}

trait Api: Service<Request, Response = ServiceResponse<Self::Out>, Error = Error> {
    type Out: MessageBody;
}
impl<B: MessageBody, S: Service<Request, Response = ServiceResponse<B>, Error = Error>> Api for S {
    type Out = B;
}

async fn read<B: MessageBody>(answer: ServiceResponse<B>) -> (u16, Value) {
    let status = answer.status().as_u16();
    let body = test::read_body(answer).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn ours(app: &impl Api, method: &str, path: &str, body: Value) -> (u16, Value) {
    let req = test::TestRequest::with_uri(path)
        .method(method.parse().unwrap())
        .insert_header(("X-Internal-Token", TOKEN))
        .set_payload(body.to_string());
    read(test::call_service(app, req.to_request()).await).await
}

struct Phone {
    key: Identity,
    id: String,
}

impl Phone {
    fn sign(&self, method: &str, path: &str, body: &str) -> Signed {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        self.key
            .sign(method, path, now as i64, body.as_bytes())
            .unwrap()
    }

    async fn send(
        &self,
        app: &impl Api,
        method: &str,
        path: &str,
        body: &str,
        signed: &Signed,
    ) -> (u16, Value) {
        let req = test::TestRequest::with_uri(path)
            .method(method.parse().unwrap())
            .insert_header(("X-Ekido-Device", self.id.as_str()))
            .insert_header(("X-Ekido-Time", signed.time.to_string()))
            .insert_header(("X-Ekido-Nonce", signed.nonce.as_str()))
            .insert_header(("X-Ekido-Signature", signed.signature.as_str()))
            .set_payload(body.to_string());
        read(test::call_service(app, req.to_request()).await).await
    }

    async fn call(&self, app: &impl Api, method: &str, path: &str, body: Value) -> (u16, Value) {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let signed = self.sign(method, path, &body);
        self.send(app, method, path, &body, &signed).await
    }

    async fn join_with(&mut self, app: &impl Api, invite: &str) -> (u16, Value) {
        self.join_as(app, invite, "android").await
    }

    async fn join_as(&mut self, app: &impl Api, invite: &str, platform: &str) -> (u16, Value) {
        self.id = "new".into();
        let body = json!({"invite": invite, "public_key": self.key.public_key(), "platform": platform, "app_version": "0.1", "hardware": "Test phone"});
        let answer = self.call(app, "POST", "/v1/devices/join", body).await;
        if answer.0 == 201 {
            self.id = answer.1["device_id"].as_str().unwrap().into();
        }
        answer
    }

    async fn join(app: &impl Api) -> Self {
        let mut phone = Self {
            key: Identity::create().unwrap(),
            id: String::new(),
        };
        let invite = ours(app, "POST", "/internal/invites", Value::Null).await.1;
        let answer = phone
            .join_with(app, invite["invite"].as_str().unwrap())
            .await;
        assert_eq!(answer.0, 201, "{answer:?}");
        phone
    }

    async fn lease(&self, app: &impl Api) -> (u16, Value) {
        self.call(
            app,
            "POST",
            "/v1/work/lease",
            json!({"condition": condition(), "models": []}),
        )
        .await
    }

    /// Answers a piece. An honest phone repeats the prompt; `word` makes up something else.
    async fn answer(&self, app: &impl Api, piece: &Value, word: Option<&str>) -> (u16, Value) {
        let answers: Vec<_> = piece["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let text = word.map_or(
                    format!("answer to {}", r["prompt"].as_str().unwrap()),
                    |w| format!("{w} {}", r["index"]),
                );
                json!({"index": r["index"], "text": text, "tokens": 4})
            })
            .collect();
        let body = json!({"lease": piece["lease"], "answers": answers, "milliseconds": 900, "condition": condition()});
        self.call(
            app,
            "POST",
            &format!("/v1/work/{}/result", piece["piece_id"].as_str().unwrap()),
            body,
        )
        .await
    }

    async fn paid(&self, app: &impl Api) -> (u64, u64) {
        let me = self.call(app, "GET", "/v1/devices/me", Value::Null).await.1;
        assert_eq!(me["today"], me["total"]);
        (
            me["total"]["rows"].as_u64().unwrap(),
            me["total"]["milli_paise"].as_u64().unwrap(),
        )
    }
}

fn condition() -> Value {
    json!({"charging": true, "unmetered": true, "battery_percent": 80, "battery_temp_dc": 310})
}

fn new_run(rows: usize) -> (Uuid, Value) {
    let id = Uuid::new_v4();
    let model = json!({"sha256": "a".repeat(64), "bytes": 5, "url": "https://example.com/m.gguf"});
    (
        id,
        json!({"run_id": id, "label": "Writing product descriptions", "model": model, "max_tokens": 128, "prompts": prompts(rows)}),
    )
}

/// Adds a run and sets how many phones must do each piece, which is random otherwise.
async fn start(app: &impl Api, store: &Store, rows: usize, copies: i32) -> Uuid {
    let (id, body) = new_run(rows);
    assert_eq!(ours(app, "POST", "/internal/runs", body).await.0, 200);
    sql(store, &format!("UPDATE pieces SET copies = {copies}")).await;
    id
}

async fn sql(store: &Store, statement: &str) {
    store
        .pool
        .get()
        .await
        .unwrap()
        .batch_execute(statement)
        .await
        .unwrap();
}

async fn view(app: &impl Api, run: Uuid) -> Value {
    ours(app, "GET", &format!("/internal/runs/{run}"), Value::Null)
        .await
        .1
}

#[actix_web::test]
async fn two_phones_share_a_run_and_one_is_unplugged_midway() {
    let (app, store) = service!();
    let run = start(&app, &store, 71, 1).await;
    let (a, b) = (Phone::join(&app).await, Phone::join(&app).await);

    // Phone A does one piece, takes another and is never heard of in time again.
    let (_, first) = a.lease(&app).await;
    assert_eq!(first["rows"].as_array().unwrap().len(), 16);
    assert_eq!(a.answer(&app, &first, None).await.0, 200);
    let (_, lost) = a.lease(&app).await;
    assert_ne!(lost["piece_id"], first["piece_id"]);
    sql(
        &store,
        "UPDATE attempts SET deadline = now() - interval '1 second' WHERE state = 'leased'",
    )
    .await;

    // Phone B does the rest, the lost piece included.
    let mut done = 0;
    loop {
        let (status, piece) = b.lease(&app).await;
        if status == 204 {
            break;
        }
        assert_eq!(b.answer(&app, &piece, None).await.0, 200);
        done += 1;
    }
    assert_eq!(done, 4);
    let (status, late) = a.answer(&app, &lost, None).await;
    assert_eq!((status, &late["error"]), (409, &json!("LEASE_ENDED")));

    let end = view(&app, run).await;
    assert_eq!(
        (&end["status"], &end["rows_done"]),
        (&json!("done"), &json!(71))
    );
    assert_eq!(a.paid(&app).await, (16, 4000));
    assert_eq!(b.paid(&app).await, (55, 13750));
    let answers = ours(
        &app,
        "GET",
        &format!("/internal/runs/{run}/answers"),
        Value::Null,
    )
    .await
    .1;
    for (i, row) in answers["answers"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            row,
            &json!({"index": i, "answer": format!("answer to sample row {i}")})
        );
    }
    assert_eq!(answers["answers"].as_array().unwrap().len(), 71);
    let few = ours(
        &app,
        "GET",
        &format!("/internal/runs/{run}/answers?limit=7"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(few["answers"].as_array().unwrap().len(), 7);
}

#[actix_web::test]
async fn a_lost_answer_costs_nothing_and_pays_once() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let phone = Phone::join(&app).await;
    let (_, piece) = phone.lease(&app).await;
    let (_, again) = phone.lease(&app).await;
    assert_eq!(
        (&again["piece_id"], &again["lease"]),
        (&piece["piece_id"], &piece["lease"])
    );
    for _ in 0..3 {
        assert_eq!(
            phone.answer(&app, &piece, None).await,
            (200, json!({"accepted": true}))
        );
    }
    assert_eq!(phone.paid(&app).await, (5, 1250));
}

#[actix_web::test]
async fn a_fast_phone_holds_up_to_16_pieces_and_each_is_paid_once() {
    let (app, store) = service!();
    for _ in 0..4 {
        start(&app, &store, 5 * 16, 1).await;
    }
    let phone = Phone::join(&app).await;
    let ask = |held: Vec<Value>| json!({"condition": condition(), "models": [], "held": held});
    let (mut pieces, mut held, mut last) = (vec![], vec![], 0);
    for _ in 0..16 {
        let (status, piece) = phone
            .call(&app, "POST", "/v1/work/lease", ask(held.clone()))
            .await;
        assert_eq!(status, 200, "{piece}");
        assert!(!held.contains(&piece["piece_id"]));
        // Each one more leaves time for the ones before it.
        let seconds = piece["deadline_seconds"].as_u64().unwrap();
        assert!(seconds > last);
        last = seconds;
        held.push(piece["piece_id"].clone());
        pieces.push(piece);
    }
    let path = "/v1/work/lease";
    assert_eq!(
        phone.call(&app, "POST", path, ask(held.clone())).await.0,
        204
    );
    // One it doesn't name was lost on the way.
    let (_, again) = phone
        .call(&app, "POST", path, ask(held[1..].to_vec()))
        .await;
    assert_eq!(again["piece_id"], held[0]);
    let nonsense = ask(vec!["x".into()]);
    assert_eq!(phone.call(&app, "POST", path, nonsense).await.0, 422);
    for piece in pieces.iter().chain(&pieces[..2]) {
        assert_eq!(phone.answer(&app, piece, None).await.0, 200);
    }
    assert_eq!(phone.paid(&app).await, (256, 64000));
}

#[actix_web::test]
async fn a_made_up_answer_is_found_and_not_paid() {
    let (app, store) = service!();
    let run = start(&app, &store, 5, 2).await;
    let (liar, a, b) = (
        Phone::join(&app).await,
        Phone::join(&app).await,
        Phone::join(&app).await,
    );
    let (_, piece) = liar.lease(&app).await;
    assert_eq!(liar.answer(&app, &piece, Some("junk")).await.0, 200);
    assert_eq!(
        liar.lease(&app).await.0,
        204,
        "never both copies to one phone"
    );
    let waiting = view(&app, run).await;
    assert_eq!(
        (&waiting["rows_done"], &waiting["rows_to_check"]),
        (&json!(0), &json!(5))
    );
    let (_, piece) = a.lease(&app).await;
    a.answer(&app, &piece, None).await;
    assert_eq!(view(&app, run).await["rows_done"], 0, "they don't agree");
    let (_, piece) = b.lease(&app).await;
    b.answer(&app, &piece, None).await;

    assert_eq!(view(&app, run).await["status"], "done");
    assert_eq!(view(&app, run).await["rows_to_check"], 0);
    assert_eq!(a.paid(&app).await.0, 5);
    assert_eq!(b.paid(&app).await.0, 5);
    assert_eq!(liar.paid(&app).await, (0, 0));
    let answers = ours(
        &app,
        "GET",
        &format!("/internal/runs/{run}/answers"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(answers["answers"][0]["answer"], "answer to sample row 0");
}

#[actix_web::test]
async fn a_finished_run_can_be_proven_and_a_changed_answer_is_found() {
    let (app, store) = service!();
    let run = start(&app, &store, 18, 1).await;
    let proof = format!("/internal/runs/{run}/proof");
    let early = ours(&app, "GET", &proof, Value::Null).await;
    assert_eq!((early.0, &early.1["error"]), (409, &json!("RUN_NOT_DONE")));
    sql(&store, "UPDATE pieces SET copies = 2 WHERE seq = 0").await;
    let phones = [
        Phone::join(&app).await,
        Phone::join(&app).await,
        Phone::join(&app).await,
    ];
    for (phone, word) in phones.iter().zip([Some("junk"), None, None]) {
        // The liar gets only the first piece; the others go on until there is nothing left for them.
        while let (200, piece) = phone.lease(&app).await {
            assert_eq!(phone.answer(&app, &piece, word).await.0, 200);
            if word.is_some() {
                break;
            }
        }
    }
    assert_eq!(view(&app, run).await["status"], "done");

    let (status, first) = ours(&app, "GET", &proof, Value::Null).await;
    assert_eq!(status, 200);
    let receipts: Vec<Receipt> = serde_json::from_value(first["receipts"].clone()).unwrap();
    assert_eq!(
        receipts.len(),
        4,
        "three copies of one piece and one of the other"
    );
    assert!(receipts.iter().all(|r| r.check().is_ok()));
    let liar = receipts.iter().find(|r| !r.accepted).unwrap();
    assert_eq!((&liar.device_id, liar.milli_paise), (&phones[0].id, 0));
    assert!(first["milli_paise"].get(&phones[0].id).is_none());
    let paid: u64 = receipts.iter().map(|r| r.milli_paise).sum();
    assert_eq!(paid, (16 + 16 + 2) * 250);

    // Both hashes can be made again from what the customer and the phones hold.
    let id = run.to_string();
    let rows = prompts(18);
    let answers: Vec<_> = rows.iter().map(|p| format!("answer to {p}")).collect();
    assert_eq!(
        first["terms_hash"],
        terms_hash(
            &id,
            &"a".repeat(64),
            128,
            250,
            rows.iter().map(String::as_str)
        )
    );
    assert_eq!(
        first["verdict_hash"],
        verdict_hash(&id, &receipts, answers.iter().map(String::as_str))
    );
    assert_eq!(ours(&app, "GET", &proof, Value::Null).await.1, first);

    sql(
        &store,
        "UPDATE attempts SET body = replace(body, 'answer', 'Answer') WHERE state = 'accepted'",
    )
    .await;
    let changed = ours(&app, "GET", &proof, Value::Null).await;
    assert_eq!(
        (changed.0, &changed.1["error"]),
        (409, &json!("PROOF_BROKEN"))
    );
}

#[actix_web::test]
async fn a_run_fails_when_nobody_agrees() {
    let (app, store) = service!();
    let run = start(&app, &store, 5, 2).await;
    for i in 0..5 {
        let phone = Phone::join(&app).await;
        let (status, piece) = phone.lease(&app).await;
        assert_eq!(status, 200, "phone {i}");
        phone.answer(&app, &piece, Some(&format!("word{i}"))).await;
        assert_eq!(phone.paid(&app).await, (0, 0));
    }
    assert_eq!(view(&app, run).await["status"], "failed");
    assert_eq!(Phone::join(&app).await.lease(&app).await.0, 204);
}

#[actix_web::test]
async fn only_sample_rows_go_to_phones() {
    let (app, _) = service!();
    let (id, mut body) = new_run(3);
    body["prompts"][1] = json!("a customer's own row");
    let (status, answer) = ours(&app, "POST", "/internal/runs", body).await;
    assert_eq!((status, &answer["error"]), (422, &json!("NOT_SAMPLE_DATA")));
    assert_eq!(
        ours(&app, "GET", &format!("/internal/runs/{id}"), Value::Null)
            .await
            .0,
        404,
        "nothing of it is kept"
    );
}

#[actix_web::test]
async fn a_run_sent_twice_is_one_run() {
    let (app, store) = service!();
    let (_, body) = new_run(20);
    for _ in 0..2 {
        assert_eq!(
            ours(&app, "POST", "/internal/runs", body.clone()).await.0,
            200
        );
    }
    let client = store.pool.get().await.unwrap();
    let pieces: i64 = client
        .query_one("SELECT count(*) FROM pieces", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(pieces, 2);
}

#[actix_web::test]
async fn an_invite_works_once() {
    let (app, _) = service!();
    let invite = ours(&app, "POST", "/internal/invites", Value::Null).await.1;
    let invite = invite["invite"].as_str().unwrap();
    let new = || Phone {
        key: Identity::create().unwrap(),
        id: String::new(),
    };
    let (mut a, mut b) = (new(), new());
    let first = a.join_with(&app, invite).await;
    assert_eq!(first.0, 201);
    assert_eq!(
        a.join_with(&app, invite).await,
        first,
        "the same phone may ask again"
    );
    assert_eq!(b.join_with(&app, invite).await.0, 403);
    assert_eq!(b.join_with(&app, "made up").await.0, 403);
}

#[actix_web::test]
async fn copied_changed_and_foreign_requests_are_refused() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let (a, b) = (Phone::join(&app).await, Phone::join(&app).await);
    let path = "/v1/work/lease";
    let body = json!({"condition": condition(), "models": []}).to_string();
    let signed = a.sign("POST", path, &body);
    assert_eq!(
        b.send(&app, "POST", path, &body, &signed).await.0,
        401,
        "another phone's signature"
    );
    assert_eq!(
        a.send(&app, "POST", path, &format!("{body} "), &signed)
            .await
            .0,
        401,
        "changed"
    );
    assert_eq!(
        a.send(&app, "POST", &format!("{path}?x=1"), &body, &signed)
            .await
            .0,
        401,
        "unsigned query"
    );
    let (_, piece) = a.send(&app, "POST", path, &body, &signed).await;
    assert_eq!(
        a.send(&app, "POST", path, &body, &signed).await.0,
        401,
        "sent again"
    );
    let (status, _) = b.answer(&app, &piece, None).await;
    assert_eq!(status, 409, "someone else's piece");
}

#[actix_web::test]
async fn a_blocked_phone_loses_its_work_and_cannot_come_back() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let (mut bad, good) = (Phone::join(&app).await, Phone::join(&app).await);
    let (_, piece) = bad.lease(&app).await;
    assert_eq!(good.lease(&app).await.0, 204);
    let path = format!("/internal/devices/{}/block", bad.id);
    assert_eq!(ours(&app, "POST", &path, Value::Null).await.0, 204);
    let (status, answer) = bad.answer(&app, &piece, None).await;
    assert_eq!((status, &answer["error"]), (403, &json!("DEVICE_BLOCKED")));
    assert_eq!(good.lease(&app).await.1["piece_id"], piece["piece_id"]);
    let invite = ours(&app, "POST", "/internal/invites", Value::Null).await.1;
    let answer = bad
        .join_with(&app, invite["invite"].as_str().unwrap())
        .await;
    assert_eq!(answer.0, 403, "the same key can't join again");
}

#[actix_web::test]
async fn a_warm_or_unplugged_phone_gets_nothing_and_a_released_piece_moves_on() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let (a, b) = (Phone::join(&app).await, Phone::join(&app).await);
    let mut warm = condition();
    warm["battery_temp_dc"] = json!(400);
    let ask = json!({"condition": warm, "models": []});
    let (status, answer) = a.call(&app, "POST", "/v1/work/lease", ask).await;
    assert_eq!((status, &answer["error"]), (409, &json!("NOT_ALLOWED_NOW")));

    let (_, piece) = a.lease(&app).await;
    let path = format!("/v1/work/{}/release", piece["piece_id"].as_str().unwrap());
    let body = json!({"lease": piece["lease"], "reason": "unplugged"});
    assert_eq!(a.call(&app, "POST", &path, body).await.0, 204);
    let (_, moved) = b.lease(&app).await;
    assert_eq!(moved["piece_id"], piece["piece_id"]);
    assert_eq!(moved["lease"], 2);
}

#[actix_web::test]
async fn the_platform_sees_one_device_its_key_and_what_it_earned() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let phone = Phone::join(&app).await;
    let (_, piece) = phone.lease(&app).await;
    assert_eq!(phone.answer(&app, &piece, None).await.0, 200);
    let path = format!("/internal/devices/{}", phone.id);
    let (status, seen) = ours(&app, "GET", &path, Value::Null).await;
    assert_eq!(
        (status, &seen["public_key"]),
        (200, &json!(phone.key.public_key()))
    );
    assert_eq!(
        (&seen["platform"], &seen["blocked"]),
        (&json!("android"), &json!(false))
    );
    let me = phone
        .call(&app, "GET", "/v1/devices/me", Value::Null)
        .await
        .1;
    assert_eq!(seen["earned"], me);
    let nobody = format!("/internal/devices/{}", Uuid::new_v4());
    assert_eq!(ours(&app, "GET", &nobody, Value::Null).await.0, 404);
}

#[actix_web::test]
async fn a_pc_without_a_battery_works_and_a_phone_that_hides_its_battery_does_not() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let ask = json!({"condition": {"charging": true, "unmetered": true}, "models": []});
    let phone = Phone::join(&app).await;
    let (status, answer) = phone
        .call(&app, "POST", "/v1/work/lease", ask.clone())
        .await;
    assert_eq!((status, &answer["error"]), (422, &json!("REQUEST_INVALID")));

    for platform in ["windows", "mac"] {
        let mut pc = Phone {
            key: Identity::create().unwrap(),
            id: String::new(),
        };
        let invite = ours(&app, "POST", "/internal/invites", Value::Null).await.1;
        let joined = pc
            .join_as(&app, invite["invite"].as_str().unwrap(), platform)
            .await;
        assert_eq!(joined.0, 201);
        let (status, _) = pc.call(&app, "POST", "/v1/work/lease", ask.clone()).await;
        assert_eq!(
            status,
            if platform == "windows" { 200 } else { 204 },
            "one piece, for the first"
        );
    }
}

#[actix_web::test]
async fn an_incomplete_result_is_refused_and_can_be_sent_again() {
    let (app, store) = service!();
    start(&app, &store, 5, 1).await;
    let phone = Phone::join(&app).await;
    let (_, piece) = phone.lease(&app).await;
    let mut short = piece.clone();
    short["rows"].as_array_mut().unwrap().pop();
    let (status, answer) = phone.answer(&app, &short, None).await;
    assert_eq!((status, &answer["error"]), (422, &json!("RESULT_INVALID")));
    assert_eq!(phone.answer(&app, &piece, None).await.0, 200);
}

#[actix_web::test]
async fn a_cancelled_run_keeps_what_is_done_and_hands_out_nothing_more() {
    let (app, store) = service!();
    let run = start(&app, &store, 32, 1).await;
    let phone = Phone::join(&app).await;
    let (_, piece) = phone.lease(&app).await;
    phone.answer(&app, &piece, None).await;
    let (_, held) = phone.lease(&app).await;
    let (_, end) = ours(
        &app,
        "POST",
        &format!("/internal/runs/{run}/cancel"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (&end["status"], &end["rows_done"]),
        (&json!("cancelled"), &json!(16))
    );
    assert_eq!(phone.answer(&app, &held, None).await.0, 409);
    assert_eq!(phone.lease(&app).await.0, 204);
}

#[actix_web::test]
async fn an_old_run_fails_instead_of_waiting_for_ever() {
    let (app, store) = service!();
    let run = start(&app, &store, 5, 1).await;
    sql(
        &store,
        "UPDATE runs SET created_at = now() - interval '25 hours'",
    )
    .await;
    assert_eq!(view(&app, run).await["status"], "failed");
}

#[actix_web::test]
async fn many_phones_at_once_never_share_a_piece() {
    let (app, store) = service!();
    let run = start(&app, &store, 100, 1).await;
    let mut phones = vec![];
    for _ in 0..8 {
        phones.push(Phone::join(&app).await);
    }
    let work = |phone: Phone| {
        let app = &app;
        async move {
            loop {
                let (status, piece) = phone.lease(app).await;
                if status == 204 {
                    return phone.paid(app).await.0;
                }
                assert_eq!(phone.answer(app, &piece, None).await.0, 200);
            }
        }
    };
    let rows = futures_util::future::join_all(phones.into_iter().map(work)).await;
    assert_eq!(rows.iter().sum::<u64>(), 100, "{rows:?}");
    assert_eq!(view(&app, run).await["status"], "done");
}

#[actix_web::test]
async fn our_own_routes_do_not_exist_without_the_token() {
    let (app, _) = service!();
    for token in ["", "wrong"] {
        let req = test::TestRequest::post()
            .uri("/internal/invites")
            .insert_header(("X-Internal-Token", token));
        assert_eq!(
            read(test::call_service(&app, req.to_request()).await)
                .await
                .0,
            404
        );
    }
    let ready = test::TestRequest::get().uri("/readyz").to_request();
    assert_eq!(read(test::call_service(&app, ready).await).await.0, 200);
}

#[::core::prelude::v1::test]
fn the_list_of_samples_is_read_one_hash_per_line() {
    let hash = sha256_hex(b"row");
    let list = crate::samples(&format!("# comment\n{hash}\r\n\nnot a hash\n"));
    assert_eq!(list.len(), 1);
    assert!(list.contains(&hash));
}
