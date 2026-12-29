import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { once } from "node:events";
import test from "node:test";
import { createPhones } from "./phones.mjs";

const model = { path: import.meta.filename, sha256: "0".repeat(64), bytes: 100, url: "http://127.0.0.1:8030/model.gguf" };
const condition = { charging: true, unmetered: true, battery_percent: 60, battery_temp_dc: 330 };

async function phone(t, rows = 16) {
  const server = createPhones({ prompts: Array.from({ length: rows }, (_, i) => `row ${i}`), model }).listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const keys = generateKeyPairSync("ed25519");
  const publicKey = keys.publicKey.export({ format: "der", type: "spki" }).subarray(12).toString("base64");
  let id = "new";
  async function call(method, path, body, change = (headers) => headers) {
    const data = body ? JSON.stringify(body) : "";
    const time = String(Math.floor(Date.now() / 1000));
    const nonce = randomBytes(16).toString("hex");
    const text = ["ekido-devices/v1", method, path, time, nonce, createHash("sha256").update(data).digest("hex")].join("\n");
    const headers = change({ "X-Ekido-Device": id, "X-Ekido-Time": time, "X-Ekido-Nonce": nonce, "X-Ekido-Signature": sign(null, Buffer.from(text), keys.privateKey).toString("base64") });
    const response = await fetch(`http://127.0.0.1:${server.address().port}${path}`, { method, headers, body: data || undefined });
    const answer = await response.text();
    return { status: response.status, body: answer ? JSON.parse(answer) : null };
  }
  const join = await call("POST", "/v1/devices/join", { invite: "test-invite", public_key: publicKey, platform: "android", app_version: "0", hardware: "test" });
  assert.equal(join.status, 201);
  id = join.body.device_id;
  return call;
}

test("a phone gets a piece, does it once and is paid once", async (t) => {
  const call = await phone(t);
  const { body: piece } = await call("POST", "/v1/work/lease", { condition, models: [] });
  assert.equal(piece.rows.length, 16);
  const result = { lease: piece.lease, answers: piece.rows.map((row) => ({ index: row.index, text: "x", tokens: 1 })), milliseconds: 5, condition };
  for (let i = 0; i < 2; i++) assert.deepEqual((await call("POST", `/v1/work/${piece.piece_id}/result`, result)).body, { accepted: true });
  assert.equal((await call("GET", "/v1/devices/me")).body.today.milli_paise, 4000);
  assert.equal((await call("POST", "/v1/work/lease", { condition, models: [] })).status, 204);
});

test("a released piece comes back with a new lease number", async (t) => {
  const call = await phone(t);
  const first = (await call("POST", "/v1/work/lease", { condition, models: [] })).body;
  assert.equal((await call("POST", `/v1/work/${first.piece_id}/release`, { lease: first.lease, reason: "paused" })).status, 204);
  const second = (await call("POST", "/v1/work/lease", { condition, models: [] })).body;
  assert.deepEqual([second.piece_id, second.lease], [first.piece_id, first.lease + 1]);
});

test("a phone that names what it holds gets more, up to 16 pieces, and otherwise the same one", async (t) => {
  const call = await phone(t, 18 * 16);
  const held = [];
  for (let i = 0; i < 16; i++) held.push((await call("POST", "/v1/work/lease", { condition, models: [], held })).body.piece_id);
  assert.equal(new Set(held).size, 16);
  assert.equal((await call("POST", "/v1/work/lease", { condition, models: [], held })).status, 204);
  assert.equal((await call("POST", "/v1/work/lease", { condition, models: [], held: held.slice(1) })).body.piece_id, held[0]);
});

test("a wrong signature and a warm phone are refused", async (t) => {
  const call = await phone(t);
  const bad = await call("GET", "/v1/devices/me", null, (headers) => ({ ...headers, "X-Ekido-Nonce": "0".repeat(32) }));
  assert.deepEqual([bad.status, bad.body.error], [401, "BAD_SIGNATURE"]);
  const warm = await call("POST", "/v1/work/lease", { condition: { ...condition, battery_temp_dc: 400 }, models: [] });
  assert.deepEqual([warm.status, warm.body.error], [409, "NOT_ALLOWED_NOW"]);
});
