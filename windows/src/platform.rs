//! The Ekido Platform API (`/v1`), as the website calls it: sign in, train, models and the assistant.
//! Every call here blocks, so the screen runs it on a background thread.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::pii;

/// Fixed on purpose: the sign-in session is only ever sent here.
const BASE: &str = "https://ekido.xyz/sepolia/v1";
const COOKIE: &str = "ekido_session";
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MIN_TEST_ROWS: usize = 20;
const MAX_CELL_CHARS: usize = 8000;
const PROBLEMS_SHOWN: usize = 8;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn local(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            code: "LOCAL".into(),
            message: message.into(),
        }
    }

    fn offline() -> Self {
        Self {
            status: 0,
            code: "OFFLINE".into(),
            message: "Couldn't reach Ekido. Check your connection and try again.".into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

#[derive(Debug, Clone, Deserialize)]
pub struct Org {
    pub org_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Me {
    #[serde(default)]
    pub user_id: Option<String>,
    pub email: Option<String>,
    #[serde(default)]
    pub orgs: Vec<Org>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Columns {
    pub input: String,
    pub answer: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Recipe {
    pub recipe_id: String,
    pub title: String,
    pub columns: Columns,
    #[serde(default)]
    pub labels: Vec<String>,
    pub quality_terms: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dataset {
    pub dataset_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Quote {
    pub quote_id: String,
    pub total_paise: u64,
    pub training_paise: u64,
    pub gst_paise: u64,
    pub eta_minutes: f64,
    pub refund_policy: String,
    #[serde(default)]
    pub prices_provisional: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Order {
    pub order_id: String,
    pub gateway_order_id: String,
    pub key_id: String,
    pub amount_paise: u64,
    pub currency: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OrderStatus {
    pub status: String,
    pub job_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Quality {
    pub floor: f64,
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Payment {
    pub order_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Member {
    pub user_id: String,
    pub email: Option<String>,
    pub role: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiKey {
    pub key_id: String,
    pub name: String,
    pub mode: String,
    pub prefix: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub monthly_total_paise: u64,
    pub jobs_included: u64,
    pub requests_included: u64,
    pub seats: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub job_id: String,
    pub model_id: Option<String>,
    pub stage: String,
    pub recipe_id: Option<String>,
    pub recipe_title: Option<String>,
    #[serde(default)]
    pub steps_done: u64,
    pub total_steps: Option<u64>,
    #[serde(default)]
    pub moved_devices: u64,
    pub quality: Option<Quality>,
    #[serde(default)]
    pub model_ready: bool,
    pub serving: Option<String>,
    pub serving_key: Option<String>,
    pub payment: Option<Payment>,
}

impl Job {
    pub fn id(&self) -> &str {
        match &self.model_id {
            Some(id) if self.job_id.is_empty() => id,
            _ => &self.job_id,
        }
    }

    pub fn finished(&self) -> bool {
        matches!(self.stage.as_str(), "passed" | "refunded" | "cancelled")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Proposal {
    pub recipe_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AssistantReply {
    pub reply: String,
    pub conversation_id: Option<String>,
    pub proposal: Option<Proposal>,
}

/// The rows of a training file, ready to upload.
pub type Row = BTreeMap<String, String>;

#[derive(Debug, Clone, Default)]
pub struct Rows {
    pub train: Vec<Row>,
    pub test: Vec<Row>,
}

/// A chosen file: as written, and with personal details removed.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub name: String,
    pub original: Rows,
    pub cleaned: Rows,
    /// How many details of each kind were removed.
    pub removed: BTreeMap<&'static str, usize>,
    pub problems: Vec<String>,
}

#[derive(Clone)]
pub struct Client {
    session: Arc<Mutex<Option<String>>>,
    /// `None` for detached or snapshot clients that must never touch the saved session file.
    file: Option<PathBuf>,
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    // No redirects: the session cookie must not follow one to another host.
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
}

fn segment(id: &str) -> Result<&str> {
    let safe = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    safe.then_some(id)
        .ok_or_else(|| ApiError::local("The server sent an id the app can't use."))
}

fn refused(status: u16, body: &Value) -> ApiError {
    let text = |value: &Value| value.as_str().map(str::to_string);
    ApiError {
        status,
        code: text(&body["error"])
            .or_else(|| text(&body["error"]["code"]))
            .unwrap_or_else(|| format!("HTTP_{status}")),
        message: text(&body["detail"])
            .or_else(|| text(&body["error"]["message"]))
            .unwrap_or_else(|| "Something went wrong. Try again.".into()),
    }
}

/// The one-time token in a pasted sign-in link (only `ekido://` or `https://ekido.xyz` /
/// `https://*.ekido.xyz`), or the pasted text if it is the bare token itself.
pub fn token_from(pasted: &str) -> Option<String> {
    let pasted = pasted.trim().trim_matches(['<', '>', '"']);
    if pasted.contains("://") {
        let lower = pasted.to_ascii_lowercase();
        let allowed = if lower.starts_with("ekido://") {
            true
        } else if let Some(rest) = lower.strip_prefix("https://") {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let host = authority.split(':').next().unwrap_or_default();
            host == "ekido.xyz" || host.ends_with(".ekido.xyz")
        } else {
            false
        };
        if !allowed {
            return None;
        }
        let (_, after) = pasted.split_once("token=")?;
        let token = after.split(['&', '#']).next().unwrap_or_default();
        return (!token.is_empty() && !token.contains(char::is_whitespace))
            .then(|| token.to_string());
    }
    if pasted.contains("token=") {
        return None;
    }
    (!pasted.is_empty() && !pasted.contains(char::is_whitespace)).then(|| pasted.to_string())
}

impl Client {
    pub fn new(data_dir: PathBuf) -> Self {
        let file = data_dir.join("session.bin");
        let session = fs::read(&file)
            .ok()
            .and_then(|sealed| dpapi::open(&sealed))
            .and_then(|bytes| String::from_utf8(bytes).ok());
        Self {
            session: Arc::new(Mutex::new(session)),
            file: Some(file),
        }
    }

    fn session(&self) -> Option<String> {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn has_session(&self) -> bool {
        self.session().is_some()
    }

    fn write_session_file(file: Option<&PathBuf>, value: Option<&str>) {
        let Some(file) = file else {
            return;
        };
        match value.and_then(|v| dpapi::seal(v.as_bytes())) {
            // Sealed to this Windows user, so a copy of the file is no use elsewhere.
            Some(sealed) => {
                let _ = fs::write(file, sealed);
            }
            None => {
                let _ = fs::remove_file(file);
            }
        }
    }

    fn keep_session(&self, value: Option<String>) {
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        Self::write_session_file(self.file.as_ref(), value.as_deref());
        *slot = value;
    }

    /// Clears the saved session only if it is still the one that sent the request.
    fn clear_session_if_matches(&self, expected: &str) -> bool {
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_deref() == Some(expected) {
            Self::write_session_file(self.file.as_ref(), None);
            *slot = None;
            true
        } else {
            false
        }
    }

    /// Removes the live session right away and returns a separate client holding that copy.
    /// Use the returned client to revoke keys and call logout without affecting a newer sign-in.
    pub fn detach_session(&self) -> Client {
        let old = {
            let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
            let old = slot.take();
            Self::write_session_file(self.file.as_ref(), None);
            old
        };
        Client {
            session: Arc::new(Mutex::new(old)),
            file: None,
        }
    }

    /// Returns a separate client carrying a copy of the current session without clearing it.
    pub fn snapshot_client(&self) -> Client {
        Client {
            session: Arc::new(Mutex::new(self.session())),
            file: None,
        }
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout_secs: u64,
    ) -> Result<ureq::Response> {
        let sent_session = self.session();
        let mut request = agent(timeout_secs).request(method, &format!("{BASE}{path}"));
        if let Some(session) = &sent_session {
            request = request.set("Cookie", &format!("{COOKIE}={session}"));
        }
        let sent = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        match sent {
            Ok(response) => Ok(response),
            Err(ureq::Error::Status(status, response)) => {
                let body = response.into_json().unwrap_or(Value::Null);
                if status == 401
                    && let Some(sent) = sent_session.as_deref()
                {
                    self.clear_session_if_matches(sent);
                }
                Err(refused(status, &body))
            }
            Err(_) => Err(ApiError::offline()),
        }
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout_secs: u64,
    ) -> Result<T> {
        self.send(method, path, body, timeout_secs)?
            .into_json()
            .map_err(|_| ApiError::local("Ekido answered in a way the app doesn't understand."))
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.call("GET", path, None, 60)
    }

    fn post<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T> {
        self.call("POST", path, Some(&body), 60)
    }

    pub fn start_sign_in(&self, email: &str) -> Result<()> {
        self.send(
            "POST",
            "/auth/email/start",
            Some(&json!({ "email": email })),
            30,
        )
        .map(|_| ())
    }

    pub fn finish_sign_in(&self, token: &str) -> Result<Me> {
        let response = self.send(
            "POST",
            "/auth/email/verify",
            Some(&json!({ "token": token })),
            30,
        )?;
        let prefix = format!("{COOKIE}=");
        let session = response
            .all("set-cookie")
            .iter()
            .find_map(|c| c.strip_prefix(&prefix))
            .and_then(|c| c.split(';').next())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| ApiError::local("Sign-in didn't return a session. Try a new link."))?;
        // Verify the account using a temporary client before saving the session cookie.
        let probe = Client {
            session: Arc::new(Mutex::new(Some(session.clone()))),
            file: None,
        };
        let me = probe.me()?;
        self.keep_session(Some(session));
        Ok(me)
    }

    pub fn sign_out(&self) {
        let old = self.detach_session();
        if old.has_session() {
            let _ = old.send("POST", "/auth/logout", None, 15);
            old.keep_session(None);
        }
    }

    pub fn me(&self) -> Result<Me> {
        self.get("/me")
    }

    pub fn create_org(&self, name: &str) -> Result<Me> {
        let _: Value = self.post("/orgs", json!({ "name": name }))?;
        self.me()
    }

    pub fn recipes(&self) -> Result<Vec<Recipe>> {
        self.get("/recipes")
    }

    pub fn upload(
        &self,
        org: &str,
        recipe: &str,
        rows: &Rows,
        removed: &BTreeMap<&'static str, usize>,
    ) -> Result<Dataset> {
        let body = json!({
            "recipe_id": recipe,
            "train": rows.train,
            "test": rows.test,
            "redactions": removed,
        });
        self.call(
            "POST",
            &format!("/orgs/{}/datasets", segment(org)?),
            Some(&body),
            180,
        )
    }

    pub fn quote(&self, org: &str, dataset: &str) -> Result<Quote> {
        self.post(
            &format!("/orgs/{}/quotes", segment(org)?),
            json!({ "dataset_id": dataset }),
        )
    }

    pub fn order(&self, quote: &str) -> Result<Order> {
        self.call(
            "POST",
            &format!("/quotes/{}/orders", segment(quote)?),
            None,
            60,
        )
    }

    pub fn order_status(&self, order: &str) -> Result<OrderStatus> {
        self.get(&format!("/orders/{}", segment(order)?))
    }

    pub fn start_job(&self, org: &str, quote: &str) -> Result<()> {
        let _: Value = self.post(
            &format!("/orgs/{}/jobs", segment(org)?),
            json!({ "quote_id": quote }),
        )?;
        Ok(())
    }

    pub fn job(&self, job: &str) -> Result<Job> {
        self.get(&format!("/jobs/{}", segment(job)?))
    }

    pub fn jobs(&self, org: &str) -> Result<Vec<Job>> {
        self.get(&format!("/orgs/{}/jobs", segment(org)?))
    }

    pub fn assistant(
        &self,
        org: &str,
        message: &str,
        conversation: Option<&str>,
    ) -> Result<AssistantReply> {
        let mut body = json!({ "message": message, "org_id": org });
        if let Some(id) = conversation {
            body["conversation_id"] = id.into();
        }
        // It runs on the server's CPU, so an answer can take a while.
        self.call("POST", "/assistant/messages", Some(&body), 120)
    }

    /// A key that may only ask hosted models. The secret is shown once and kept in memory only.
    pub fn make_predict_key(&self, org: &str, mode: &str) -> Result<(String, String)> {
        #[derive(Deserialize)]
        struct Key {
            key_id: String,
            secret: String,
        }
        let key: Key = self.post(
            &format!("/orgs/{}/api-keys", segment(org)?),
            json!({ "name": "Ekido for Windows", "mode": mode, "scopes": ["models.predict"] }),
        )?;
        Ok((key.key_id, key.secret))
    }

    pub fn revoke_key(&self, org: &str, key: &str) -> Result<()> {
        let org = segment(org)?;
        let key = segment(key)?;
        self.send("DELETE", &format!("/orgs/{org}/api-keys/{key}"), None, 15)?;
        Ok(())
    }

    /// Links this PC's signed identity note to the signed-in Ekido account (`ekido.xyz/my-devices`).
    pub fn link_device(&self, body: &Value) -> Result<()> {
        self.send("POST", "/me/devices", Some(body), 30)?;
        Ok(())
    }

    pub fn predict(&self, model: &str, key: &str, prompt: &str) -> Result<String> {
        let url = format!("{BASE}/models/{}/predict", segment(model)?);
        let sent = agent(90)
            .post(&url)
            .set("Authorization", &format!("Bearer {key}"))
            .send_json(json!({ "inputs": [prompt] }));
        match sent {
            Ok(response) => {
                let body: Value = response.into_json().unwrap_or(Value::Null);
                Ok(body["outputs"][0]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .into())
            }
            Err(ureq::Error::Status(status, response)) => Err(refused(
                status,
                &response.into_json().unwrap_or(Value::Null),
            )),
            Err(_) => Err(ApiError::offline()),
        }
    }

    /// Saves a finished model into the user's Downloads folder and says where.
    pub fn download(&self, model: &str) -> Result<PathBuf> {
        let id = segment(model)?;
        let short: String = id.chars().take(8).collect();
        self.save(
            &format!("/models/{id}/download"),
            &format!("ekido-model-{short}"),
            "zip",
        )
    }

    pub fn invoice(&self, org: &str, order: &str) -> Result<PathBuf> {
        let (org, order) = (segment(org)?, segment(order)?);
        let short: String = order.chars().take(8).collect();
        self.save(
            &format!("/orgs/{org}/invoices/{order}"),
            &format!("ekido-invoice-{short}"),
            "pdf",
        )
    }

    pub fn export_data(&self) -> Result<PathBuf> {
        self.save("/me/data-export", "ekido-my-data", "zip")
    }

    fn save(&self, path: &str, stem: &str, fallback: &str) -> Result<PathBuf> {
        let mut response = self.send("GET", path, None, 3600)?;
        // Storage may hand out a signed link elsewhere: follow it without the session.
        if (300..400).contains(&response.status()) {
            let next = response
                .header("location")
                .filter(|l| l.starts_with("https://"))
                .ok_or_else(|| ApiError::local("The download link wasn't usable."))?
                .to_string();
            response = agent(3600)
                .get(&next)
                .call()
                .map_err(|_| ApiError::offline())?;
        }
        let extension = response
            .header("content-disposition")
            .and_then(|d| d.split_once("filename="))
            .map(|(_, name)| name.trim_matches(['"', ';', ' ']))
            .and_then(|name| name.split_once('.'))
            .map(|(_, ext)| ext.to_string())
            .filter(|ext| ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
            .unwrap_or_else(|| fallback.into());
        let home = std::env::var_os("USERPROFILE")
            .ok_or_else(|| ApiError::local("Couldn't find your Downloads folder."))?;
        let folder = PathBuf::from(home).join("Downloads");
        let target = folder.join(format!("{stem}.{extension}"));
        let part = folder.join(format!("{stem}.part"));
        let written = fs::File::create(&part).and_then(|mut file| {
            std::io::copy(&mut response.into_reader(), &mut file)?;
            file.flush()
        });
        if written.and_then(|()| fs::rename(&part, &target)).is_err() {
            let _ = fs::remove_file(&part);
            return Err(ApiError::local(
                "The download didn't finish. Check your disk space.",
            ));
        }
        Ok(target)
    }

    pub fn members(&self, org: &str) -> Result<Vec<Member>> {
        #[derive(Deserialize)]
        struct Team {
            members: Vec<Member>,
        }
        let team: Team = self.get(&format!("/orgs/{}", segment(org)?))?;
        Ok(team.members)
    }

    pub fn invite(&self, org: &str, email: &str) -> Result<()> {
        let _: Value = self.post(
            &format!("/orgs/{}/members", segment(org)?),
            json!({ "email": email, "role": "member" }),
        )?;
        Ok(())
    }

    pub fn remove_member(&self, org: &str, user: &str) -> Result<()> {
        let path = format!("/orgs/{}/members/{}", segment(org)?, segment(user)?);
        self.send("DELETE", &path, None, 30).map(|_| ())
    }

    pub fn keys(&self, org: &str) -> Result<Vec<ApiKey>> {
        self.get(&format!("/orgs/{}/api-keys", segment(org)?))
    }

    /// A test key for the user's own software. It never touches real money.
    pub fn make_key(&self, org: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Key {
            secret: String,
        }
        let key: Key = self.post(
            &format!("/orgs/{}/api-keys", segment(org)?),
            json!({ "name": "My software", "mode": "test", "scopes": ["models.read", "models.predict"] }),
        )?;
        Ok(key.secret)
    }

    pub fn plans(&self) -> Result<Vec<Plan>> {
        #[derive(Deserialize)]
        struct Plans {
            plans: Vec<Plan>,
        }
        let all: Plans = self.get("/plans")?;
        Ok(all.plans)
    }

    pub fn plan(&self, org: &str) -> Result<String> {
        let answer: Value = self.get(&format!("/orgs/{}/plan", segment(org)?))?;
        Ok(answer["plan"].as_str().unwrap_or_default().to_string())
    }

    pub fn delete_me(&self) -> Result<()> {
        let sent_session = self.session();
        self.send("DELETE", "/me", None, 30)?;
        if let Some(sent) = sent_session.as_deref() {
            self.clear_session_if_matches(sent);
        }
        Ok(())
    }
}

/// A plain sentence, put into the shape the recipe's model was trained on.
pub fn model_prompt(recipe: Option<&str>, value: &str) -> String {
    let shape = match recipe {
        Some("ticket-sorter-hinglish") => Some((
            "Sort this customer support ticket into exactly one category: complaint, order, question, refund or other.",
            "Ticket",
            "Category",
        )),
        Some("invoice-fields") => Some((
            "Extract vendor, invoice_no, date, total and gstin from this invoice as JSON.",
            "Invoice",
            "JSON",
        )),
        Some("product-descriptions") => Some((
            "Write a short, friendly product description from these details.",
            "Product",
            "Description",
        )),
        Some("faq-bot-hinglish") => Some((
            "Answer the customer's question for the clinic, in the language they used.",
            "Question",
            "Answer",
        )),
        Some("review-sentiment") => Some((
            "Is this review positive, negative or neutral? Answer with one word.",
            "Review",
            "Sentiment",
        )),
        _ => None,
    };
    match shape {
        Some((instruction, input, answer)) => {
            format!("{instruction}\n{input}: {}\n{answer}:", value.trim())
        }
        None => value.trim().to_string(),
    }
}

/// RFC 4180 CSV: quoted fields, doubled quotes, commas and newlines inside quotes.
pub fn parse_csv(text: &str) -> std::result::Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let finish = |row: &mut Vec<String>, rows: &mut Vec<Vec<String>>| {
        if row.iter().any(|c| !c.trim().is_empty()) {
            rows.push(std::mem::take(row));
        }
        row.clear();
    };
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' && chars.peek() == Some(&'"') {
                cell.push('"');
                chars.next();
            } else if c == '"' {
                quoted = false;
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cell));
                finish(&mut row, &mut rows);
            }
            _ => cell.push(c),
        }
    }
    if quoted {
        return Err(
            "A quoted value is never closed. Check the file for a stray quote mark.".into(),
        );
    }
    row.push(cell);
    finish(&mut row, &mut rows);
    Ok(rows)
}

/// The recipe's two columns, split into train and test: a "split" column when there is one, else every fifth row.
pub fn rows_for_recipe(rows: &[Vec<String>], recipe: &Recipe) -> std::result::Result<Rows, String> {
    if rows.len() < 2 {
        return Err("The file needs a header row and some examples.".into());
    }
    let header: Vec<String> = rows[0].iter().map(|h| h.trim().to_lowercase()).collect();
    let at = |name: &str| header.iter().position(|h| *h == name.to_lowercase());
    let (input, answer) = (&recipe.columns.input, &recipe.columns.answer);
    let (Some(input_at), Some(answer_at)) = (at(input), at(answer)) else {
        return Err(format!(
            "The file needs the columns \"{input}\" and \"{answer}\". It has: {}.",
            rows[0].join(", ")
        ));
    };
    let split_at = at("split");
    let mut out = Rows::default();
    for (i, cells) in rows[1..].iter().enumerate() {
        let cell = |at: usize| cells.get(at).map(|c| c.trim()).unwrap_or_default();
        let row = Row::from([
            (input.clone(), cell(input_at).to_string()),
            (answer.clone(), cell(answer_at).to_string()),
        ]);
        let is_test = match split_at {
            Some(at) => cell(at).eq_ignore_ascii_case("test"),
            None => i % 5 == 4,
        };
        if is_test {
            out.test.push(row);
        } else {
            out.train.push(row);
        }
    }
    Ok(out)
}

/// The same checks the Platform runs on upload, so every problem shows at once.
pub fn check_rows(rows: &Rows, recipe: &Recipe) -> Vec<String> {
    let (input, answer) = (&recipe.columns.input, &recipe.columns.answer);
    let labels: Vec<String> = recipe.labels.iter().map(|l| l.to_lowercase()).collect();
    let mut problems = Vec::new();
    if rows.train.is_empty() {
        problems.push("There are no training rows.".to_string());
    }
    if rows.test.len() < MIN_TEST_ROWS {
        problems.push(format!(
            "At least {MIN_TEST_ROWS} test rows are needed; this file has {}.",
            rows.test.len()
        ));
    }
    for (split, list) in [("train", &rows.train), ("test", &rows.test)] {
        for (n, row) in list.iter().enumerate() {
            for column in [input, answer] {
                let value = row.get(column).map(|v| v.trim()).unwrap_or_default();
                if value.is_empty() {
                    problems.push(format!("{split} row {}: \"{column}\" is empty.", n + 1));
                } else if value.chars().count() > MAX_CELL_CHARS {
                    problems.push(format!("{split} row {}: \"{column}\" is too long.", n + 1));
                }
            }
            let value = row.get(answer).map(|v| v.trim().to_lowercase());
            if let Some(value) = value.filter(|v| !v.is_empty())
                && !labels.is_empty()
                && !labels.contains(&value)
            {
                problems.push(format!(
                    "{split} row {}: \"{answer}\" must be one of {}.",
                    n + 1,
                    recipe.labels.join(", ")
                ));
            }
        }
    }
    let key = |row: &Row| {
        row.get(input)
            .map(|v| v.trim().to_lowercase())
            .unwrap_or_default()
    };
    let seen: std::collections::HashSet<String> = rows.train.iter().map(key).collect();
    let leaked = rows.test.iter().filter(|r| seen.contains(&key(r))).count();
    if leaked > 0 {
        problems.push(format!("{leaked} test rows also appear in training."));
    }
    let more = problems.len().saturating_sub(PROBLEMS_SHOWN);
    problems.truncate(PROBLEMS_SHOWN);
    if more > 0 {
        problems.push(format!("…and {more} more."));
    }
    problems
}

/// Removes personal details on this PC. A fixed list of answer labels is never rewritten.
fn clean(rows: &Rows, recipe: &Recipe) -> (Rows, BTreeMap<&'static str, usize>) {
    let mut removed = BTreeMap::new();
    let mut strip = |list: &[Row]| {
        list.iter()
            .map(|row| {
                row.iter()
                    .map(|(column, value)| {
                        if !recipe.labels.is_empty() && *column == recipe.columns.answer {
                            return (column.clone(), value.clone());
                        }
                        let stripped = pii::strip(value);
                        for span in &stripped.spans {
                            *removed.entry(span.kind.label()).or_insert(0) += 1;
                        }
                        (column.clone(), stripped.redacted)
                    })
                    .collect()
            })
            .collect()
    };
    let cleaned = Rows {
        train: strip(&rows.train),
        test: strip(&rows.test),
    };
    (cleaned, removed)
}

/// Reads a chosen CSV file and gets it ready to upload. Nothing leaves the PC here.
pub fn prepare(path: &std::path::Path, recipe: &Recipe) -> Result<Prepared> {
    let file = fs::File::open(path).map_err(|_| ApiError::local("Couldn't open that file."))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ApiError::local("Couldn't read that file."))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ApiError::local("That file is over 10 MB."));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| ApiError::local("Save the file as CSV (UTF-8) and choose it again."))?;
    let table = parse_csv(&text).map_err(ApiError::local)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    finish(name, &table, recipe)
}

/// Examples typed in the app, as (input, right answer).
pub fn prepare_typed(pairs: &[(String, String)], recipe: &Recipe) -> Result<Prepared> {
    let mut table = vec![vec![
        recipe.columns.input.clone(),
        recipe.columns.answer.clone(),
    ]];
    table.extend(pairs.iter().map(|(i, a)| vec![i.clone(), a.clone()]));
    finish("Typed examples".into(), &table, recipe)
}

fn finish(name: String, table: &[Vec<String>], recipe: &Recipe) -> Result<Prepared> {
    let original = rows_for_recipe(table, recipe).map_err(ApiError::local)?;
    let (cleaned, removed) = clean(&original, recipe);
    let problems = check_rows(&cleaned, recipe);
    Ok(Prepared {
        name,
        original,
        cleaned,
        removed,
        problems,
    })
}

pub fn rupees(paise: u64) -> String {
    format!("₹{}.{:02}", paise / 100, paise % 100)
}

/// Windows DPAPI: encrypts for the signed-in Windows user only.
pub(crate) mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn run(input: &[u8], protect: bool) -> Option<Vec<u8>> {
        let source = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input.len()).ok()?,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: `source` points at `input`, which outlives the call; Windows allocates `out`.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &source,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &source,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        // SAFETY: Windows filled `out` with `cbData` bytes, which are freed right after copying.
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            Some(bytes)
        }
    }

    pub fn seal(plain: &[u8]) -> Option<Vec<u8>> {
        run(plain, true)
    }

    pub fn open(sealed: &[u8]) -> Option<Vec<u8>> {
        run(sealed, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            recipe_id: "review-sentiment".into(),
            title: "Review sentiment".into(),
            columns: Columns {
                input: "text".into(),
                answer: "label".into(),
            },
            labels: vec!["positive".into(), "negative".into()],
            quality_terms: String::new(),
        }
    }

    #[test]
    fn a_pasted_link_gives_its_token() {
        let link = "https://ekido.xyz/login/verify?token=abc_123&x=1";
        assert_eq!(token_from(link).as_deref(), Some("abc_123"));
        assert_eq!(token_from("  abc_123 ").as_deref(), Some("abc_123"));
        assert_eq!(token_from("https://ekido.xyz/login"), None);
        assert_eq!(token_from("two words"), None);
    }

    #[test]
    fn csv_keeps_quoted_commas_and_newlines() {
        let rows =
            parse_csv("text,label\r\n\"good, \"\"very\"\"\nnice\",positive\r\n\r\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], vec!["good, \"very\"\nnice", "positive"]);
        assert!(parse_csv("a\n\"open").is_err());
    }

    #[test]
    fn rows_are_split_checked_and_stripped() {
        let mut csv = String::from("text,label\n");
        for i in 0..100 {
            csv.push_str(&format!("review {i} call 9876543210,positive\n"));
        }
        let rows = rows_for_recipe(&parse_csv(&csv).unwrap(), &recipe()).unwrap();
        assert_eq!((rows.train.len(), rows.test.len()), (80, 20));
        assert!(check_rows(&rows, &recipe()).is_empty());
        let (cleaned, removed) = clean(&rows, &recipe());
        assert_eq!(removed.get("PHONE"), Some(&100));
        assert!(cleaned.train[0]["text"].contains("[PHONE]"));
        assert_eq!(cleaned.train[0]["label"], "positive");
    }

    #[test]
    fn a_short_file_says_what_is_wrong() {
        let rows = rows_for_recipe(&parse_csv("text,label\nhi,maybe\n").unwrap(), &recipe());
        let problems = check_rows(&rows.unwrap(), &recipe());
        assert!(problems.iter().any(|p| p.contains("test rows")));
        assert!(problems.iter().any(|p| p.contains("must be one of")));
    }

    #[test]
    fn an_id_cannot_change_the_path() {
        assert!(segment("../me").is_err());
        assert!(segment("job_1-a").is_ok());
    }

    #[test]
    fn the_session_is_sealed_and_opens_again() {
        let sealed = dpapi::seal(b"secret").unwrap();
        assert_ne!(sealed, b"secret");
        assert_eq!(dpapi::open(&sealed).unwrap(), b"secret");
    }

    #[test]
    fn stale_401_does_not_clear_a_newer_session() {
        let dir = std::env::temp_dir().join(format!("ekido-session-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let client = Client::new(dir.clone());
        client.keep_session(Some("old-session".into()));
        let detached = client.detach_session();

        // Detaching clears the live client and file right away, while keeping the copy for logout.
        assert!(!client.has_session());
        assert!(!dir.join("session.bin").exists());
        assert_eq!(detached.session().as_deref(), Some("old-session"));

        // A newer sign-in happens while the old request or sign-out is still running.
        client.keep_session(Some("new-session".into()));
        assert!(!client.clear_session_if_matches("old-session"));
        assert_eq!(client.session().as_deref(), Some("new-session"));
        assert!(dir.join("session.bin").exists());

        // Clearing on the detached copy must never affect the live client or the file on disk.
        assert!(detached.clear_session_if_matches("old-session"));
        assert!(!detached.has_session());
        assert_eq!(client.session().as_deref(), Some("new-session"));
        assert!(dir.join("session.bin").exists());

        // A matching 401 clears the current session and removes the file.
        assert!(client.clear_session_if_matches("new-session"));
        assert!(!client.has_session());
        assert!(!dir.join("session.bin").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_from_only_accepts_ekido_hosts_or_bare_tokens() {
        assert_eq!(token_from("abc123token").as_deref(), Some("abc123token"));
        assert_eq!(
            token_from("ekido://login?token=abc123").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            token_from("https://ekido.xyz/login?token=xyz987&x=1").as_deref(),
            Some("xyz987")
        );
        assert_eq!(
            token_from("https://app.ekido.xyz/login?token=sub456#frag").as_deref(),
            Some("sub456")
        );
        assert_eq!(token_from("https://evil.example/login?token=steal"), None);
        assert_eq!(
            token_from("https://ekido.xyz.evil.example/?token=steal"),
            None
        );
        assert_eq!(token_from("http://ekido.xyz/login?token=insecure"), None);
        assert_eq!(token_from("foo?token=bar"), None);
    }
}
