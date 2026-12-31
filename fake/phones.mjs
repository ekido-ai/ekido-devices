// A stand-in for the phone's routes in docs/api/devices-v1.md, to try the Android app without a database.
// It checks signatures like the real service, but pays every answer and compares nothing.
//   node fake/phones.mjs <prompts.json> <model.gguf> [phones.json]       then: adb reverse tcp:8030 tcp:8030
// phones.json remembers who joined, so a restart doesn't lose them.
import { createServer } from "node:http";
import { createHash, createPublicKey, randomUUID, verify } from "node:crypto";
import { createReadStream, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const PIECE_ROWS = 16;
const MOST_PIECES = 16; // in one phone's hands
const PAY = 250; // thousandths of a paisa for a row
const ED25519 = Buffer.from("302a300506032b6570032100", "hex"); // what DER puts in front of the 32 key bytes

class Refused extends Error {
  constructor(status, code) {
    super(code);
    Object.assign(this, { status, code });
  }
}

export function createPhones({ prompts, model, invite = "test-invite", log = () => {}, known = {}, remember = () => {} }) {
  const newDevice = (key) => ({ key, rows: 0, pieces: 0, hands: new Map(), done: new Set() });
  const devices = new Map(Object.entries(known).map(([id, key]) => [id, newDevice(key)]));
  const nonces = new Set();
  const waiting = [];
  for (let i = 0; i + PIECE_ROWS <= prompts.length; i += PIECE_ROWS) waiting.push({ id: randomUUID(), lease: 0, prompts: prompts.slice(i, i + PIECE_ROWS) });

  function check(request, body, publicKey) {
    const time = request.headers["x-ekido-time"];
    const nonce = request.headers["x-ekido-nonce"] ?? "";
    if (Math.abs(Date.now() / 1000 - Number(time)) > 300 || !/^[0-9a-f]{32}$/.test(nonce) || nonces.has(nonce)) throw new Refused(401, "BAD_SIGNATURE");
    const text = ["ekido-devices/v1", request.method, request.url, time, nonce, createHash("sha256").update(body).digest("hex")].join("\n");
    const key = createPublicKey({ key: Buffer.concat([ED25519, Buffer.from(publicKey, "base64")]), format: "der", type: "spki" });
    if (!verify(null, Buffer.from(text), key, Buffer.from(request.headers["x-ekido-signature"] ?? "", "base64"))) throw new Refused(401, "BAD_SIGNATURE");
    nonces.add(nonce);
  }

  function sendModel(request, response) {
    const start = Number(/^bytes=(\d+)-$/.exec(request.headers.range ?? "")?.[1] ?? 0);
    if (start >= model.bytes) return response.writeHead(416).end();
    response.writeHead(start ? 206 : 200, { "Content-Length": model.bytes - start });
    createReadStream(model.path, { start }).on("error", () => response.destroy()).pipe(response);
  }

  function answer(request, body) {
    const joining = request.url === "/v1/devices/join";
    const data = body.length ? JSON.parse(body) : {};
    if (joining) {
      check(request, body, data.public_key);
      if (data.invite !== invite) throw new Refused(403, "INVITE_INVALID");
      const id = randomUUID();
      devices.set(id, newDevice(data.public_key));
      remember(Object.fromEntries([...devices].map(([each, device]) => [each, device.key])));
      log("joined", data.hardware);
      return [201, { device_id: id }];
    }
    const id = request.headers["x-ekido-device"];
    const device = devices.get(id);
    if (!device) throw new Refused(401, "BAD_SIGNATURE");
    check(request, body, device.key);
    if (request.url === "/v1/devices/me") {
      const earned = { pieces: device.pieces, rows: device.rows, milli_paise: device.rows * PAY };
      return [200, { device_id: id, today: earned, week: earned, total: earned }];
    }
    if (request.url === "/v1/work/lease") {
      const { charging, unmetered, battery_temp_dc: warmth } = data.condition;
      if (!charging || !unmetered || warmth >= 400) throw new Refused(409, "NOT_ALLOWED_NOW");
      // A piece the phone doesn't name was lost on the way: it gets the same one again.
      let piece = [...device.hands.values()].find((each) => !(data.held ?? []).includes(each.id));
      if (!piece) {
        if (device.hands.size >= MOST_PIECES || !waiting.length) return [204];
        piece = waiting.shift();
        piece.lease++;
        device.hands.set(piece.id, piece);
      }
      return [200, {
        piece_id: piece.id, lease: piece.lease, kind: "bulk", label: "Writing product descriptions", deadline_seconds: 600, max_tokens: 128,
        model: { sha256: model.sha256, bytes: model.bytes, url: model.url }, rows: piece.prompts.map((prompt, index) => ({ index, prompt })),
      }];
    }
    const [, pieceId, action] = /^\/v1\/work\/([0-9a-f-]+)\/(result|release)$/.exec(request.url) ?? [];
    if (!pieceId) throw new Refused(404, "NOT_FOUND");
    if (device.done.has(pieceId) && action === "result") return [200, { accepted: true }];
    const piece = device.hands.get(pieceId);
    if (piece?.lease !== data.lease) throw new Refused(409, "LEASE_ENDED");
    if (action === "release") {
      waiting.unshift(piece);
      device.hands.delete(pieceId);
      log("released", data.reason);
      return [204];
    }
    if (data.answers.length !== PIECE_ROWS || data.answers.some((row, i) => row.index !== i || row.tokens > 128)) throw new Refused(422, "RESULT_INVALID");
    const tokens = data.answers.reduce((sum, row) => sum + row.tokens, 0);
    log("done", `${tokens} tokens in ${data.milliseconds} ms, ${data.condition.battery_temp_dc === undefined ? "no battery" : `${data.condition.battery_temp_dc / 10} C, ${data.condition.battery_percent}%`}`, JSON.stringify(data.answers[0].text.slice(0, 100)));
    device.hands.delete(pieceId);
    device.done.add(pieceId);
    Object.assign(device, { rows: device.rows + PIECE_ROWS, pieces: device.pieces + 1 });
    return [200, { accepted: true }];
  }

  return createServer(async (request, response) => {
    if (request.method === "GET" && request.url === "/model.gguf") return sendModel(request, response);
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    let result;
    try {
      result = answer(request, Buffer.concat(chunks));
    } catch (error) {
      result = error instanceof Refused ? [error.status, { error: error.code }] : [422, { error: "REQUEST_INVALID" }];
      log("refused", request.url, result[1].error);
    }
    const text = result[1] ? JSON.stringify(result[1]) : "";
    response.writeHead(result[0], { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(text) }).end(text);
  });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const [, , promptsFile, path, phonesFile] = process.argv;
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  const model = { path, sha256: hash.digest("hex"), bytes: statSync(path).size, url: "http://127.0.0.1:8030/model.gguf" };
  const log = (...words) => console.log(new Date().toLocaleTimeString("en-GB"), ...words);
  const known = phonesFile && existsSync(phonesFile) ? JSON.parse(readFileSync(phonesFile, "utf8")) : {};
  const remember = (phones) => phonesFile && writeFileSync(phonesFile, JSON.stringify(phones));
  createPhones({ prompts: JSON.parse(readFileSync(promptsFile, "utf8")), model, log, known, remember }).listen(8030, "127.0.0.1", () => log("ready, invite: test-invite"));
}
