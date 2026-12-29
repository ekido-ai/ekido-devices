// A stand-in for the bulk-run routes in docs/api/bulk-runs-v1.md, so the website can be built before the real service exists.
// Nothing here runs a model: the answers are made up. Node only, nothing to install.
import { createServer } from "node:http";
import { randomUUID } from "node:crypto";
import { pathToFileURL } from "node:url";

const ORG = "00000000-0000-4000-8000-000000000001";
const MODEL = {
  model_id: "sample-product-descriptions",
  name: "Product descriptions (sample)",
  input_column: "attributes",
  price_paise_per_1000_rows: 500,
  max_rows: 5000,
};
const MAX_BYTES = 2_000_000;

const NAMES = ["t-shirt", "kurta", "steel bottle", "cotton bedsheet", "backpack"];
const COLOURS = ["navy", "maroon", "white", "olive", "black"];
const FEATURES = ["easy to wash", "gift box included", "two pockets", "soft finish", "one-year warranty"];
const pick = (list, n) => list[n % list.length];

export function sampleCsv() {
  const lines = Array.from({ length: MODEL.max_rows }, (_, i) => {
    const text = `name: ${pick(NAMES, i)}; colour: ${pick(COLOURS, Math.floor(i / 5))}; item: ${i + 1}; feature: ${pick(FEATURES, Math.floor(i / 25))}`;
    return `"${text}"`;
  });
  return `${MODEL.input_column}\n${lines.join("\n")}\n`;
}
const SAMPLE = sampleCsv();
const SAMPLE_LINES = SAMPLE.split("\n");

function answerFor(input) {
  const fields = Object.fromEntries(input.split("; ").map((part) => part.split(": ")));
  return `[made up] A ${fields.colour} ${fields.name} with ${fields.feature}.`;
}

class Refused extends Error {
  constructor(status, code, detail) {
    super(detail);
    Object.assign(this, { status, code });
  }
}
const notFound = () => new Refused(404, "NOT_FOUND", "No such run, model or team.");

export function createFake({ runSeconds = 60, now = Date.now } = {}) {
  const runs = new Map();

  // A run's state comes from the time that has passed, so there are no timers to clean up.
  function settle(run) {
    if (run.startedAt === null || run.ended) return;
    const name = run.file_name.toLowerCase();
    const wait = name.includes("slow") ? 20_000 : 2_000;
    const passed = now() - run.startedAt - wait;
    if (passed < 0) return void (run.status = "queued");
    const length = runSeconds * 1000;
    const pauseAt = 0.4 * length;
    let working = passed;
    if (name.includes("pause") && passed > pauseAt) working = Math.max(pauseAt, passed - 15_000);
    const part = Math.min(1, working / length);
    run.status = "running";
    run.rows_done = Math.floor(run.rows_total * part);
    run.seconds_left = part < 0.05 ? null : Math.ceil((length - working) / 1000);
    if (name.includes("fail") && part >= 0.6) end(run, "failed", "The run stopped because too few devices were free. Nothing was charged.");
    else if (part >= 1) end(run, "done");
  }
  function end(run, status, error = null) {
    Object.assign(run, { status, error, ended: true, seconds_left: null, finished_at: new Date(now()).toISOString() });
  }
  function view(run) {
    settle(run);
    const { rows, startedAt, ended, ...shown } = run;
    return { ...shown, preview: rows.slice(0, Math.min(20, run.rows_done)).map((input, i) => ({ row: i + 1, input, answer: answerFor(input) })) };
  }

  function upload({ model_id, file_name, csv }) {
    if (model_id !== MODEL.model_id) throw notFound();
    if (typeof file_name !== "string" || typeof csv !== "string") throw new Refused(422, "ROWS_INVALID", "Send file_name and csv as text.");
    if (file_name.toLowerCase().includes("down")) throw new Refused(503, "DEVICES_UNAVAILABLE", "The device service isn't answering. Try again in a minute.");
    const [header, ...lines] = csv.replace(/^\uFEFF/, "").replaceAll("\r\n", "\n").trimEnd().split("\n");
    if (!header.split(",").includes(MODEL.input_column)) throw new Refused(422, "ROWS_INVALID", `The first line must have a column called "${MODEL.input_column}".`);
    if (lines.length === 0) throw new Refused(422, "ROWS_INVALID", "The file has no rows.");
    if (lines.length > MODEL.max_rows) throw new Refused(422, "ROWS_INVALID", `At most ${MODEL.max_rows} rows in one file.`);
    if (![header, ...lines].every((line, i) => line === SAMPLE_LINES[i])) {
      throw new Refused(403, "SAMPLE_DATA_ONLY", "For now a bulk run takes only our sample file.");
    }
    const rowsPaise = Math.ceil((lines.length * MODEL.price_paise_per_1000_rows) / 1000);
    const gst = Math.round(rowsPaise * 0.18);
    const run = {
      run_id: randomUUID(), status: "quoted", model_id, model_name: MODEL.name, file_name,
      rows_total: lines.length, rows_done: 0, seconds_left: null,
      price: { rows_paise: rowsPaise, gst_paise: gst, total_paise: rowsPaise + gst, charged: false },
      error: null, created_at: new Date(now()).toISOString(), started_at: null, finished_at: null,
      rows: lines.map((line) => line.replace(/^"|"$/g, "")), startedAt: null, ended: false,
    };
    runs.set(run.run_id, run);
    return run;
  }

  function start(run) {
    settle(run);
    if (run.ended) throw new Refused(409, "NOT_READY", "This run has already ended.");
    if (run.startedAt === null) Object.assign(run, { startedAt: now(), started_at: new Date(now()).toISOString(), status: "queued" });
  }
  function cancel(run) {
    settle(run);
    if (run.ended) throw new Refused(409, "NOT_READY", "This run has already ended.");
    end(run, "cancelled");
  }
  function results(run) {
    settle(run);
    if (run.status !== "done") throw new Refused(409, "NOT_READY", "The results are ready when the run is done.");
    const lines = run.rows.map((input) => `"${input}","${answerFor(input)}"`);
    return `${MODEL.input_column},answer\n${lines.join("\n")}\n`;
  }

  function route(method, url, body) {
    const { pathname: path } = url;
    const org = { org_id: ORG, name: "Fake team" };
    if (method === "GET" && path === "/v1/me") {
      return [200, { user_id: "fake-user", email: "fake@example.invalid", name: "Fake person", orgs: [{ ...org, role: "owner" }] }];
    }
    if (method === "GET" && path === `/v1/orgs/${ORG}`) {
      return [200, { ...org, members: [{ user_id: "fake-user", email: "fake@example.invalid", role: "owner", status: "joined" }] }];
    }
    const base = `/v1/orgs/${ORG}/bulk-runs`;
    if (path !== base && !path.startsWith(`${base}/`)) throw notFound();
    const [id, action] = path.slice(base.length + 1).split("/");
    if (!id) {
      if (method === "POST") return [201, view(upload(body ?? {}))];
      if (method === "GET") return [200, { runs: [...runs.values()].reverse().slice(0, 50).map((run) => ({ ...view(run), preview: [] })) }];
    }
    if (method === "GET" && id === "models" && !action) return [200, { models: [MODEL] }];
    if (method === "GET" && id === "sample.csv" && !action) {
      if (url.searchParams.get("model_id") !== MODEL.model_id) throw notFound();
      return [200, SAMPLE];
    }
    const run = runs.get(id);
    if (!run) throw notFound();
    if (method === "GET" && !action) return [200, view(run)];
    if (method === "GET" && action === "results.csv") return [200, results(run)];
    if (method === "POST" && action === "start") return start(run), [200, view(run)];
    if (method === "POST" && action === "cancel") return cancel(run), [200, view(run)];
    throw notFound();
  }

  return createServer(async (request, response) => {
    const origin = request.headers.origin ?? "";
    // Only a site running on this computer may read the answers.
    if (/^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?$/.test(origin)) {
      response.setHeader("Access-Control-Allow-Origin", origin);
      response.setHeader("Access-Control-Allow-Credentials", "true");
      response.setHeader("Access-Control-Allow-Headers", "Content-Type");
      response.setHeader("Access-Control-Allow-Methods", "GET, POST, DELETE");
      response.setHeader("Vary", "Origin");
    }
    if (request.method === "OPTIONS") return response.writeHead(204).end();
    const send = (status, body) => {
      const csv = typeof body === "string";
      response.writeHead(status, { "Content-Type": csv ? "text/csv; charset=utf-8" : "application/json" });
      response.end(csv ? body : JSON.stringify(body));
    };
    try {
      const chunks = [];
      let size = 0;
      for await (const chunk of request) {
        size += chunk.length;
        if (size <= MAX_BYTES) chunks.push(chunk);
      }
      if (size > MAX_BYTES) throw new Refused(413, "TOO_LARGE", "The file is larger than 2 MB.");
      let body;
      try {
        body = size ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : undefined;
      } catch {
        throw new Refused(422, "ROWS_INVALID", "The request isn't valid JSON.");
      }
      send(...route(request.method, new URL(request.url, "http://fake"), body));
    } catch (error) {
      if (error instanceof Refused) return send(error.status, { error: error.code, detail: error.message });
      console.error(error);
      send(500, { error: "FAKE_BROKE", detail: "The fake server has a bug. See its terminal." });
    }
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const port = Number(process.env.FAKE_PORT ?? 8031);
  const runSeconds = Number(process.env.FAKE_RUN_SECONDS ?? 60);
  createFake({ runSeconds }).listen(port, "127.0.0.1", () => console.log(`Fake bulk runs on http://127.0.0.1:${port} (a run takes about ${runSeconds} s)`));
}
