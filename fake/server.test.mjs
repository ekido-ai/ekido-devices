import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { createFake, sampleCsv } from "./server.mjs";

let clock = Date.parse("2026-12-29T18:00:00Z");
const fake = createFake({ runSeconds: 60, now: () => clock });
let base;
before(async () => {
  await new Promise((done) => fake.listen(0, "127.0.0.1", done));
  base = `http://127.0.0.1:${fake.address().port}/v1`;
  const me = await (await fetch(`${base}/me`)).json();
  base += `/orgs/${me.orgs[0].org_id}/bulk-runs`;
});
after(() => fake.close());

const model_id = "sample-product-descriptions";
const call = async (path, body, method = body ? "POST" : "GET") => {
  const answer = await fetch(base + path, { method, body: body && JSON.stringify(body), headers: { "Content-Type": "application/json" } });
  const text = await answer.text();
  return { status: answer.status, body: answer.headers.get("content-type")?.startsWith("text/csv") ? text : JSON.parse(text) };
};
const upload = (file_name, csv = sampleCsv()) => call("", { model_id, file_name, csv });
const began = async (name) => {
  const { body } = await upload(name);
  await call(`/${body.run_id}/start`, undefined, "POST");
  return `/${body.run_id}`;
};

test("a run goes from a price to a file with every answer", async () => {
  const sample = (await call(`/sample.csv?model_id=${model_id}`)).body;
  const { status, body } = await upload("listings.csv", sample);
  assert.equal(status, 201);
  assert.equal(body.status, "quoted");
  assert.deepEqual(body.price, { rows_paise: 2500, gst_paise: 450, total_paise: 2950, charged: false });
  const run = `/${body.run_id}`;
  assert.equal((await call(`${run}/results.csv`)).body.error, "NOT_READY");
  assert.equal((await call(`${run}/start`, undefined, "POST")).body.status, "queued");
  clock += 32_000;
  const half = (await call(run)).body;
  assert.equal(half.status, "running");
  assert.equal(half.rows_done, 2500);
  assert.equal(half.seconds_left, 30);
  assert.equal(half.preview.length, 20);
  assert.equal((await call(`${run}/start`, undefined, "POST")).body.rows_done, 2500, "starting twice changes nothing");
  clock += 60_000;
  assert.equal((await call(run)).body.status, "done");
  const lines = (await call(`${run}/results.csv`)).body.trimEnd().split("\n");
  assert.equal(lines.length, 5001);
  assert.equal(lines[0], "attributes,answer");
  assert.equal((await call("")).body.runs[0].run_id, body.run_id);
});

test("every state in the contract can be seen", async () => {
  const slow = await began("slow.csv");
  const paused = await began("pause.csv");
  const failing = await began("fail.csv");
  const stopped = await began("a.csv");
  clock += 3_000;
  assert.equal((await call(slow)).body.status, "queued");
  assert.equal((await call(stopped)).body.seconds_left, null, "no guess at the very start");
  assert.equal((await call(`${stopped}/cancel`, undefined, "POST")).body.status, "cancelled");
  assert.equal((await call(`${stopped}/start`, undefined, "POST")).status, 409);
  clock += 27_000;
  const before = (await call(paused)).body.rows_done;
  clock += 5_000;
  assert.equal((await call(paused)).body.rows_done, before);
  clock += 10_000;
  const failed = (await call(failing)).body;
  assert.equal(failed.status, "failed");
  assert.match(failed.error, /Nothing was charged/);
});

test("bad uploads are refused with the contract's codes", async () => {
  assert.equal((await upload("a.csv", 'attributes\n"my own shop"\n')).body.error, "SAMPLE_DATA_ONLY");
  assert.equal((await upload("a.csv", "wrong\nx\n")).body.error, "ROWS_INVALID");
  assert.equal((await upload("a.csv", "attributes\n")).body.error, "ROWS_INVALID");
  assert.equal((await upload("a.csv", `${sampleCsv()}"one more"\n`)).body.error, "ROWS_INVALID");
  assert.equal((await upload("a.csv", "x".repeat(2_100_000))).status, 413);
  assert.equal((await upload("down.csv")).status, 503);
  assert.equal((await call("/no-such-run")).status, 404);
});

test("a sample saved by Excel on Windows still counts as the sample", async () => {
  assert.equal((await upload("a.csv", `\uFEFF${sampleCsv().replaceAll("\n", "\r\n")}`)).status, 201);
});
