//! Everything the service remembers, in its own Postgres schema.

use std::collections::BTreeMap;

use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod, Transaction};
use ekido_devices_core::{
    files::{hex, sha256_hex},
    messages::{Earned, Join, Kind, Me, Model, Piece, PieceResult, Platform, Release, Row},
    proof::{terms_hash, verdict_hash, Receipt},
    signing::Signed,
};
use serde::{Deserialize, Serialize};
use tokio_postgres::{types::Json, NoTls};
use uuid::Uuid;

use crate::{
    agree::{decide, Decision},
    error::ApiError,
};

/// Measured on a phone: it answers 16 rows side by side, faster than smaller or larger groups.
const ROWS_PER_PIECE: usize = 16;
/// In one phone's hands: 256 rows, what an NPU answers together.
pub const MOST_PIECES: usize = 16;
/// Two of ten pieces are done twice. A phone can't tell which.
const TWICE_OUT_OF_256: u8 = 51;
/// ₹2.50 for 1,000 rows, in thousandths of a paisa. Test money.
pub const MILLI_PAISE_PER_ROW: i64 = 250;
/// A run nobody finishes in a day fails instead of waiting for ever.
const RUN_HOURS: i32 = 24;

type Result<T> = std::result::Result<T, ApiError>;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRun {
    pub run_id: Uuid,
    /// Shown to phone owners, so never a customer's words.
    pub label: String,
    pub model: Model,
    pub max_tokens: u32,
    pub prompts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RunView {
    pub run_id: Uuid,
    pub status: String,
    pub rows_total: i32,
    pub rows_done: i64,
    /// Answered once, and waiting for a different device to do them again as a check.
    pub rows_to_check: i64,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DeviceView {
    pub device_id: Uuid,
    pub platform: String,
    pub app_version: String,
    pub hardware: String,
    pub blocked: bool,
    pub seconds_since_seen: i64,
    pub rows_accepted: i64,
    pub copies_rejected: i64,
}

/// One device for its owner's page. The Platform checks with `public_key` that the device itself said whose it is.
#[derive(Debug, Serialize)]
pub struct OneDevice {
    pub public_key: String,
    pub platform: String,
    pub hardware: String,
    pub blocked: bool,
    pub seconds_since_seen: i64,
    pub earned: Me,
}

/// What the Coordinator needs to put a finished run on the chain, and what anyone needs to check it again.
#[derive(Debug, Serialize)]
pub struct RunProof {
    pub run_id: Uuid,
    pub terms_hash: String,
    pub verdict_hash: String,
    /// What each device earned in this run, in thousandths of a paisa.
    pub milli_paise: BTreeMap<String, u64>,
    pub receipts: Vec<Receipt>,
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|_| ApiError::new(503, "UNAVAILABLE", "Try again in a minute."))?;
    Ok(bytes)
}

fn lease_ended() -> ApiError {
    ApiError::new(
        409,
        "LEASE_ENDED",
        "This piece is no longer yours. Ask for another.",
    )
}

/// Long enough for a slow phone: four tokens a second, and half an hour more if the model must be fetched first.
fn seconds_for(rows: usize, max_tokens: i32, has_model: bool) -> i32 {
    60 + rows as i32 * max_tokens / 4 + if has_model { 0 } else { 1800 }
}

#[derive(Clone)]
pub struct Store {
    pub(crate) pool: Pool,
}

impl Store {
    pub fn new(url: &str) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let manager = Manager::from_config(
            url.parse()?,
            NoTls, // the database is on this machine
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        Ok(Self {
            pool: Pool::builder(manager).max_size(8).build()?,
        })
    }

    pub async fn migrate(&self) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        tx.batch_execute(include_str!("schema.sql")).await?;
        Ok(tx.commit().await?)
    }

    pub async fn ready(&self) -> Result<()> {
        self.pool
            .get()
            .await?
            .query_one(
                "SELECT 1 FROM (SELECT count(*) FROM runs WHERE false) x",
                &[],
            )
            .await?;
        Ok(())
    }

    // ---------------------------------------------------------------- devices

    pub async fn invite(&self, hours: i32) -> Result<String> {
        let code = hex(&random::<16>()?);
        self.pool.get().await?.execute(
            "INSERT INTO invites (code_sha256, expires_at) VALUES ($1, now() + make_interval(hours => $2))",
            &[&sha256_hex(code.as_bytes()), &hours],
        ).await?;
        Ok(code)
    }

    /// Joining twice with the same invite and key gives the same device, so a lost answer can be asked for again.
    pub async fn join(&self, body: &Join) -> Result<Uuid> {
        let refused = || {
            ApiError::new(
                403,
                "INVITE_INVALID",
                "This invite doesn't work. Ask for a new one.",
            )
        };
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let code = sha256_hex(body.invite.as_bytes());
        let invite = tx
            .query_opt("SELECT device_id, expires_at > now() FROM invites WHERE code_sha256 = $1 FOR UPDATE", &[&code])
            .await?
            .ok_or_else(refused)?;
        if let Some(used_by) = invite.get::<_, Option<Uuid>>(0) {
            let same = tx
                .query_opt(
                    "SELECT id FROM devices WHERE id = $1 AND public_key = $2",
                    &[&used_by, &body.public_key],
                )
                .await?;
            return same.map(|row| row.get(0)).ok_or_else(refused);
        }
        if !invite.get::<_, bool>(1) {
            return Err(refused());
        }
        let platform = match body.platform {
            Platform::Android => "android",
            Platform::Windows => "windows",
            Platform::Mac => "mac",
        };
        let id = Uuid::new_v4();
        let added = tx.execute(
            "INSERT INTO devices (id, public_key, platform, app_version, hardware) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (public_key) DO NOTHING",
            &[&id, &body.public_key, &platform, &body.app_version, &body.hardware],
        ).await?;
        if added == 0 {
            return Err(refused()); // this key already belongs to a device: an invite must not bring a blocked one back
        }
        tx.execute(
            "UPDATE invites SET device_id = $1 WHERE code_sha256 = $2",
            &[&id, &code],
        )
        .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// The device's key, and whether it is blocked.
    pub async fn device(&self, id: Uuid) -> Result<Option<(String, bool)>> {
        let row = self
            .pool
            .get()
            .await?
            .query_opt(
                "SELECT public_key, blocked FROM devices WHERE id = $1",
                &[&id],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    pub async fn is_pc(&self, id: Uuid) -> Result<bool> {
        let sql = "SELECT platform IN ('windows', 'mac') FROM devices WHERE id = $1";
        Ok(self.pool.get().await?.query_one(sql, &[&id]).await?.get(0))
    }

    /// False if this request was seen before.
    pub async fn first_time(&self, device: Uuid, nonce: &str) -> Result<bool> {
        let client = self.pool.get().await?;
        // Twice the allowed clock difference: an older request is refused for its time anyway.
        client
            .execute(
                "DELETE FROM nonces WHERE seen_at < now() - interval '11 minutes'",
                &[],
            )
            .await?;
        let new = client
            .execute(
                "INSERT INTO nonces (device_id, nonce) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                &[&device, &nonce],
            )
            .await?;
        client
            .execute(
                "UPDATE devices SET seen_at = now() WHERE id = $1",
                &[&device],
            )
            .await?;
        Ok(new == 1)
    }

    pub async fn devices(&self) -> Result<Vec<DeviceView>> {
        let rows = self.pool.get().await?.query(
            "SELECT d.id, d.platform, d.app_version, d.hardware, d.blocked, extract(epoch FROM now() - d.seen_at)::bigint, \
                    coalesce(sum(p.row_count) FILTER (WHERE a.state = 'accepted'), 0)::bigint, count(*) FILTER (WHERE a.state = 'rejected') \
             FROM devices d LEFT JOIN attempts a ON a.device_id = d.id LEFT JOIN pieces p ON p.id = a.piece_id \
             GROUP BY d.id ORDER BY d.joined_at",
            &[],
        ).await?;
        Ok(rows
            .iter()
            .map(|r| DeviceView {
                device_id: r.get(0),
                platform: r.get(1),
                app_version: r.get(2),
                hardware: r.get(3),
                blocked: r.get(4),
                seconds_since_seen: r.get(5),
                rows_accepted: r.get(6),
                copies_rejected: r.get(7),
            })
            .collect())
    }

    pub async fn one(&self, device: Uuid) -> Result<OneDevice> {
        let sql = "SELECT public_key, platform, hardware, blocked, extract(epoch FROM now() - seen_at)::bigint FROM devices WHERE id = $1";
        let row = self.pool.get().await?.query_opt(sql, &[&device]).await?;
        let row = row.ok_or_else(ApiError::not_found)?;
        Ok(OneDevice {
            public_key: row.get(0),
            platform: row.get(1),
            hardware: row.get(2),
            blocked: row.get(3),
            seconds_since_seen: row.get(4),
            earned: self.me(device).await?,
        })
    }

    /// Work it holds goes to others at once. What was accepted before stays accepted.
    pub async fn block(&self, device: Uuid) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        if tx
            .execute(
                "UPDATE devices SET blocked = true WHERE id = $1",
                &[&device],
            )
            .await?
            == 0
        {
            return Err(ApiError::not_found());
        }
        tx.execute(
            "UPDATE attempts SET state = 'rejected', reason = 'blocked', finished_at = now() WHERE device_id = $1 AND state IN ('leased', 'returned')",
            &[&device],
        ).await?;
        Ok(tx.commit().await?)
    }

    pub async fn me(&self, device: Uuid) -> Result<Me> {
        // Days and weeks as people in India see them.
        let row = self.pool.get().await?.query_one(
            "WITH done AS (SELECT p.row_count, a.milli_paise, a.finished_at AT TIME ZONE 'Asia/Kolkata' AS at, now() AT TIME ZONE 'Asia/Kolkata' AS today \
                           FROM attempts a JOIN pieces p ON p.id = a.piece_id WHERE a.device_id = $1 AND a.state = 'accepted') \
             SELECT count(*) FILTER (WHERE at >= date_trunc('day', today)), coalesce(sum(row_count) FILTER (WHERE at >= date_trunc('day', today)), 0)::bigint, \
                    coalesce(sum(milli_paise) FILTER (WHERE at >= date_trunc('day', today)), 0)::bigint, \
                    count(*) FILTER (WHERE at >= date_trunc('week', today)), coalesce(sum(row_count) FILTER (WHERE at >= date_trunc('week', today)), 0)::bigint, \
                    coalesce(sum(milli_paise) FILTER (WHERE at >= date_trunc('week', today)), 0)::bigint, \
                    count(*), coalesce(sum(row_count), 0)::bigint, coalesce(sum(milli_paise), 0)::bigint FROM done",
            &[&device],
        ).await?;
        let earned = |i: usize| Earned {
            pieces: row.get::<_, i64>(i) as u32,
            rows: row.get::<_, i64>(i + 1) as u32,
            milli_paise: row.get::<_, i64>(i + 2) as u64,
        };
        Ok(Me {
            device_id: device.to_string(),
            today: earned(0),
            week: earned(3),
            total: earned(6),
        })
    }

    // ---------------------------------------------------------------- runs

    /// Safe to call twice with the same run.
    pub async fn add_run(&self, run: &NewRun) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        let new = tx.execute(
            "INSERT INTO runs (id, label, model, max_tokens, rows_total) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (id) DO NOTHING",
            &[&run.run_id, &run.label, &Json(&run.model), &(run.max_tokens as i32), &(run.prompts.len() as i32)],
        ).await?;
        if new == 0 {
            return Ok(());
        }
        let insert = tx.prepare("INSERT INTO pieces (id, run_id, seq, prompts, row_count, copies) VALUES ($1, $2, $3, $4, $5, $6)").await?;
        for (seq, prompts) in run.prompts.chunks(ROWS_PER_PIECE).enumerate() {
            let copies = if random::<1>()?[0] < TWICE_OUT_OF_256 {
                2
            } else {
                1
            };
            tx.execute(
                &insert,
                &[
                    &Uuid::new_v4(),
                    &run.run_id,
                    &(seq as i32),
                    &Json(prompts),
                    &(prompts.len() as i32),
                    &copies,
                ],
            )
            .await?;
        }
        Ok(tx.commit().await?)
    }

    pub async fn run(&self, id: Uuid) -> Result<RunView> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        sweep(&tx).await?;
        let r = tx.query_opt(
            "SELECT r.status, r.rows_total, r.error, coalesce(sum(p.row_count) FILTER (WHERE p.answers IS NOT NULL), 0)::bigint, \
                    coalesce(sum(p.row_count) FILTER (WHERE p.answers IS NULL AND EXISTS \
                        (SELECT 1 FROM attempts a WHERE a.piece_id = p.id AND a.state = 'returned')), 0)::bigint \
             FROM runs r LEFT JOIN pieces p ON p.run_id = r.id WHERE r.id = $1 GROUP BY r.id",
            &[&id],
        ).await?.ok_or_else(ApiError::not_found)?;
        tx.commit().await?;
        Ok(RunView {
            run_id: id,
            status: r.get(0),
            rows_total: r.get(1),
            error: r.get(2),
            rows_done: r.get(3),
            rows_to_check: r.get(4),
        })
    }

    /// The finished answers in order, with their row numbers from 0.
    pub async fn answers(&self, id: Uuid, limit: i64) -> Result<Vec<(i32, String)>> {
        let rows = self.pool.get().await?.query(
            "SELECT seq, answers FROM pieces WHERE run_id = $1 AND answers IS NOT NULL ORDER BY seq LIMIT $2",
            &[&id, &limit],
        ).await?;
        let all = rows.iter().flat_map(|r| {
            let (seq, Json(texts)): (i32, Json<Vec<String>>) = (r.get(0), r.get(1));
            texts
                .into_iter()
                .enumerate()
                .map(move |(i, text)| (seq * ROWS_PER_PIECE as i32 + i as i32, text))
        });
        Ok(all.take(limit as usize).collect())
    }

    /// The same answer every time: a finished run doesn't change.
    pub async fn proof(&self, id: Uuid) -> Result<RunProof> {
        let client = self.pool.get().await?;
        let run = client
            .query_opt(
                "SELECT status, model, max_tokens FROM runs WHERE id = $1",
                &[&id],
            )
            .await?
            .ok_or_else(ApiError::not_found)?;
        if run.get::<_, &str>(0) != "done" {
            return Err(ApiError::new(
                409,
                "RUN_NOT_DONE",
                "A run has a proof when every row is done.",
            ));
        }
        let (Json(model), max_tokens): (Json<Model>, i32) = (run.get(1), run.get(2));
        let (mut prompts, mut answers) = (Vec::new(), Vec::new());
        for piece in client
            .query(
                "SELECT prompts, answers FROM pieces WHERE run_id = $1 ORDER BY seq",
                &[&id],
            )
            .await?
        {
            let (Json(asked), Json(got)): (Json<Vec<String>>, Json<Vec<String>>) =
                (piece.get(0), piece.get(1));
            prompts.extend(asked);
            answers.extend(got);
        }
        let receipts: Vec<Receipt> = client.query(
            "SELECT a.device_id, d.public_key, a.piece_id, a.signed_at, a.nonce, a.signature, a.body, a.state = 'accepted', a.milli_paise \
             FROM attempts a JOIN pieces p ON p.id = a.piece_id JOIN devices d ON d.id = a.device_id \
             WHERE p.run_id = $1 AND a.state IN ('accepted', 'rejected') ORDER BY p.seq, a.lease",
            &[&id],
        ).await?.iter().map(|r| Receipt {
            device_id: r.get::<_, Uuid>(0).to_string(),
            public_key: r.get(1),
            piece_id: r.get::<_, Uuid>(2).to_string(),
            time: r.get(3),
            nonce: r.get(4),
            signature: r.get(5),
            body_sha256: sha256_hex(r.get::<_, &str>(6).as_bytes()),
            accepted: r.get(7),
            milli_paise: r.get::<_, i64>(8) as u64,
        }).collect();
        // Never hand on a proof that wouldn't hold.
        if let Some(bad) = receipts.iter().find(|r| r.check().is_err()) {
            tracing::error!(run = %id, piece = %bad.piece_id, "a kept signature doesn't match any more");
            return Err(ApiError::new(
                409,
                "PROOF_BROKEN",
                "A kept result doesn't match its signature.",
            ));
        }
        let mut milli_paise = BTreeMap::new();
        for r in receipts.iter().filter(|r| r.accepted) {
            *milli_paise.entry(r.device_id.clone()).or_default() += r.milli_paise;
        }
        Ok(RunProof {
            run_id: id,
            terms_hash: terms_hash(
                &id.to_string(),
                &model.sha256,
                max_tokens as u32,
                MILLI_PAISE_PER_ROW as u64,
                prompts.iter().map(String::as_str),
            ),
            verdict_hash: verdict_hash(
                &id.to_string(),
                &receipts,
                answers.iter().map(String::as_str),
            ),
            milli_paise,
            receipts,
        })
    }

    pub async fn cancel(&self, id: Uuid) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        end_run(&tx, id, "cancelled", None).await?;
        Ok(tx.commit().await?)
    }

    // ---------------------------------------------------------------- work

    /// `held` are the pieces the phone says it has.
    pub async fn lease(
        &self,
        device: Uuid,
        models: &[String],
        held: &[Uuid],
    ) -> Result<Option<Piece>> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        sweep(&tx).await?;
        // A piece that the phone doesn't name was lost on the way: it gets the same one again, so a lost answer costs nothing.
        const PIECE: &str = "SELECT p.id, p.prompts, r.label, r.max_tokens, r.model";
        let lost = tx.query_opt(
            &format!("{PIECE}, a.lease, ceil(extract(epoch FROM a.deadline - now()))::int FROM attempts a JOIN pieces p ON p.id = a.piece_id \
                      JOIN runs r ON r.id = p.run_id WHERE a.device_id = $1 AND a.state = 'leased' AND a.piece_id <> ALL($2) ORDER BY a.deadline LIMIT 1"),
            &[&device, &held],
        ).await?;
        let (row, lease, seconds) = if let Some(row) = lost {
            let (lease, seconds) = (row.get::<_, i32>(5), row.get::<_, i32>(6));
            (row, lease, seconds)
        } else {
            let in_hand = tx.query_one(
                "SELECT count(*), coalesce(sum(p.row_count), 0)::bigint FROM attempts a JOIN pieces p ON p.id = a.piece_id WHERE a.device_id = $1 AND a.state = 'leased'",
                &[&device],
            ).await?;
            let (pieces, rows): (i64, i64) = (in_hand.get(0), in_hand.get(1));
            if pieces as usize >= MOST_PIECES {
                tx.commit().await?;
                return Ok(None);
            }
            let found = tx.query_opt(
                &format!("{PIECE} FROM pieces p JOIN runs r ON r.id = p.run_id WHERE p.answers IS NULL AND r.status = 'running' \
                      AND (SELECT count(*) FROM attempts a WHERE a.piece_id = p.id AND a.state IN ('leased', 'returned')) < p.copies \
                      AND NOT EXISTS (SELECT 1 FROM attempts a WHERE a.piece_id = p.id AND a.device_id = $1 AND a.state IN ('leased', 'returned')) \
                      ORDER BY (r.model->>'sha256' = ANY($2)) DESC, r.created_at, p.seq LIMIT 1"),
                &[&device, &models],
            ).await?;
            let Some(row) = found else {
                tx.commit().await?;
                return Ok(None);
            };
            let (Json(prompts), Json(model)): (Json<Vec<String>>, Json<Model>) =
                (row.get(1), row.get(4));
            let seconds = seconds_for(
                rows as usize + prompts.len(),
                row.get(3),
                models.contains(&model.sha256),
            );
            let lease: i32 = tx.query_one(
                "INSERT INTO attempts (piece_id, lease, device_id, deadline) \
                 SELECT $1::uuid, coalesce(max(lease), 0) + 1, $2::uuid, now() + make_interval(secs => $3) FROM attempts WHERE piece_id = $1 RETURNING lease",
                &[&row.get::<_, Uuid>(0), &device, &f64::from(seconds)],
            ).await?.get(0);
            (row, lease, seconds)
        };
        tx.commit().await?;
        let (Json(prompts), Json(model)): (Json<Vec<String>>, Json<Model>) =
            (row.get(1), row.get(4));
        Ok(Some(Piece {
            piece_id: row.get::<_, Uuid>(0).to_string(),
            lease: lease as u32,
            kind: Kind::Bulk,
            label: row.get(2),
            deadline_seconds: seconds.max(0) as u32,
            max_tokens: row.get::<_, i32>(3) as u32,
            model,
            rows: prompts
                .into_iter()
                .enumerate()
                .map(|(i, prompt)| Row {
                    index: i as u32,
                    prompt,
                })
                .collect(),
        }))
    }

    /// Takes the answers, and settles the piece when enough copies are in. Each accepted copy is paid once, here and nowhere else.
    /// `text` is the request as it was signed; it is kept so the signature can be checked again.
    pub async fn finish(
        &self,
        device: Uuid,
        piece: Uuid,
        body: &PieceResult,
        text: &str,
        signed: &Signed,
    ) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        sweep(&tx).await?;
        let row = tx.query_opt(
            "SELECT a.state, p.row_count, r.max_tokens, p.copies, p.run_id, a.reason FROM attempts a JOIN pieces p ON p.id = a.piece_id \
             JOIN runs r ON r.id = p.run_id WHERE a.piece_id = $1 AND a.lease = $2 AND a.device_id = $3",
            &[&piece, &(body.lease as i32), &device],
        ).await?.ok_or_else(lease_ended)?;
        match row.get::<_, &str>(0) {
            "leased" => {}
            // Already sent. A phone is never told that its copy was rejected: that would show which pieces are compared.
            "returned" | "accepted" | "rejected" => return Ok(()),
            _ => return Err(lease_ended()),
        }
        let (rows, max_tokens): (i32, i32) = (row.get(1), row.get(2));
        let fits = body.answers.len() == rows as usize
            && body.answers.iter().enumerate().all(|(i, a)| {
                a.index as usize == i
                    && a.tokens <= max_tokens as u32
                    && a.text.len() <= 64 * max_tokens as usize
                    && !a.text.contains('\0')
            });
        if !fits {
            return Err(ApiError::new(
                422,
                "RESULT_INVALID",
                "Send one answer for each row, in order and within max_tokens.",
            ));
        }
        tx.execute(
            "UPDATE attempts SET state = 'returned', body = $1, signed_at = $2, nonce = $3, signature = $4, finished_at = now() WHERE piece_id = $5 AND lease = $6",
            &[&text, &signed.time, &signed.nonce, &signed.signature, &piece, &(body.lease as i32)],
        ).await?;

        let back = tx.query("SELECT lease, body::jsonb FROM attempts WHERE piece_id = $1 AND state = 'returned' ORDER BY lease", &[&piece]).await?;
        let copies: Vec<Vec<String>> = back
            .iter()
            .map(|r| {
                let Json(result): Json<PieceResult> = r.get(1);
                result.answers.into_iter().map(|a| a.text).collect()
            })
            .collect();
        match decide(&copies, row.get::<_, i32>(3) as usize) {
            Decision::Wait => {}
            Decision::AskAnother => {
                tx.execute(
                    "UPDATE pieces SET copies = copies + 1 WHERE id = $1",
                    &[&piece],
                )
                .await?;
            }
            Decision::GiveUp => {
                end_run(
                    &tx,
                    row.get(4),
                    "failed",
                    Some("The devices didn't agree on the answers. Nothing was charged."),
                )
                .await?
            }
            Decision::Accept(accepted) => {
                for (attempt, ok) in back.iter().zip(&accepted) {
                    let (state, pay) = if *ok {
                        ("accepted", i64::from(rows) * MILLI_PAISE_PER_ROW)
                    } else {
                        ("rejected", 0)
                    };
                    tx.execute("UPDATE attempts SET state = $1, milli_paise = $2 WHERE piece_id = $3 AND lease = $4",
                               &[&state, &pay, &piece, &attempt.get::<_, i32>(0)]).await?;
                }
                let best = copies
                    .iter()
                    .zip(&accepted)
                    .find(|(_, ok)| **ok)
                    .map(|(c, _)| c);
                tx.execute(
                    "UPDATE pieces SET answers = $1 WHERE id = $2",
                    &[&Json(best), &piece],
                )
                .await?;
                tx.execute(
                    "UPDATE runs SET status = 'done', finished_at = now() WHERE id = $1 AND status = 'running' \
                     AND NOT EXISTS (SELECT 1 FROM pieces WHERE run_id = $1 AND answers IS NULL)",
                    &[&row.get::<_, Uuid>(4)],
                ).await?;
            }
        }
        Ok(tx.commit().await?)
    }

    pub async fn release(&self, device: Uuid, piece: Uuid, body: &Release) -> Result<()> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        tx.execute(
            "UPDATE attempts SET state = 'released', reason = $1, finished_at = now() WHERE piece_id = $2 AND lease = $3 AND device_id = $4 AND state = 'leased'",
            &[&format!("{:?}", body.reason).to_lowercase(), &piece, &(body.lease as i32), &device],
        ).await?;
        Ok(tx.commit().await?)
    }
}

/// Work changes hands one request at a time. Simple and safe for a few hundred phones; lock per run when that gets slow.
async fn lock(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext(current_schema()))",
        &[],
    )
    .await?;
    Ok(())
}

/// Takes back pieces whose time is up, and ends runs that nobody finished.
async fn sweep(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("UPDATE attempts SET state = 'expired', finished_at = now() WHERE state = 'leased' AND deadline < now()", &[]).await?;
    for run in tx.query("SELECT id FROM runs WHERE status = 'running' AND created_at < now() - make_interval(hours => $1)", &[&RUN_HOURS]).await? {
        end_run(tx, run.get(0), "failed", Some("Too few devices were free. Nothing was charged.")).await?;
    }
    Ok(())
}

async fn end_run(tx: &Transaction<'_>, id: Uuid, status: &str, error: Option<&str>) -> Result<()> {
    let ended = tx.execute("UPDATE runs SET status = $1, error = $2, finished_at = now() WHERE id = $3 AND status = 'running'", &[&status, &error, &id]).await?;
    if ended == 1 {
        tx.execute(
            "UPDATE attempts SET state = 'expired', finished_at = now() WHERE state = 'leased' AND piece_id IN (SELECT id FROM pieces WHERE run_id = $1)",
            &[&id],
        ).await?;
    }
    Ok(())
}
