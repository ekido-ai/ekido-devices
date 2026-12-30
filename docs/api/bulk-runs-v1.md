# Bulk runs: what the website calls

A bulk run takes a file of rows and a model the team owns, and gives back the same file with an answer for each row. Phones do the work.
The website calls these routes on `ekido-platform`, with the usual sign-in cookie, under the same `/v1` as every other route.

**Build against the fake today:** `node fake/server.mjs` (see [Trying it](#trying-it)). The real routes will answer the same way.

## Rules

- **Sample data only, for now.** The server accepts only sample files it knows. Anything else is refused with `SAMPLE_DATA_ONLY`. The page should say so before the upload, and offer the sample file.
- **Test mode.** The price is shown, nothing is charged.
- **Never show which devices work on a run, or how many.** The API doesn't send it.
- Money is in whole paise. Times are UTC, ISO 8601.

## Routes

| Call | What it does |
|---|---|
| `GET /v1/orgs/{org_id}/bulk-runs/models` | The models this team can use |
| `GET /v1/orgs/{org_id}/bulk-runs/sample.csv?model_id=` | A sample file with 5,000 rows |
| `POST /v1/orgs/{org_id}/bulk-runs` | Upload a file, get a price. Nothing starts yet |
| `POST /v1/orgs/{org_id}/bulk-runs/{run_id}/start` | Start it. Safe to call twice |
| `GET /v1/orgs/{org_id}/bulk-runs` | The team's runs, newest first, 50 at most |
| `GET /v1/orgs/{org_id}/bulk-runs/{run_id}` | One run and its progress. Ask every 3 seconds while it is `queued` or `running` |
| `POST /v1/orgs/{org_id}/bulk-runs/{run_id}/cancel` | Stop it. Finished rows are kept |
| `GET /v1/orgs/{org_id}/bulk-runs/{run_id}/results.csv` | The file with an `answer` column. Only when `done` |

### Models

```json
{"models": [{"model_id": "sample-product-descriptions", "name": "Product descriptions (sample)", "input_column": "attributes",
  "price_paise_per_1000_rows": 500, "max_rows": 5000}]}
```

An empty list means the team has no model yet: send them to the Train page.

### Upload

```json
{"model_id": "sample-product-descriptions", "file_name": "listings.csv", "csv": "attributes\n\"name: t-shirt; ...\"\n"}
```

At most 2 MB and `max_rows` rows. The file needs a header row with the model's `input_column`. For now that is the only column
allowed, and every row must be one from the sample file: any of them, in any order.
The answer (201) is a run with status `quoted`.

### A run

```json
{"run_id": "5f0c2f0e-6f0e-4c55-9b0e-6d9b8b1b7a10", "status": "running",
 "model_id": "sample-product-descriptions", "model_name": "Product descriptions (sample)", "file_name": "listings.csv",
 "rows_total": 5000, "rows_done": 1840, "rows_to_check": 64, "seconds_left": 95,
 "price": {"rows_paise": 2500, "gst_paise": 450, "total_paise": 2950, "charged": false},
 "preview": [{"row": 1, "input": "name: t-shirt; ...", "answer": "This navy cotton t-shirt ..."}],
 "error": null,
 "created_at": "2026-12-29T18:00:00Z", "started_at": "2026-12-29T18:01:00Z", "finished_at": null}
```

- `seconds_left` is an estimate, and `null` until there is enough to go on. Show "working it out", never a made-up time.
- `preview` has the first finished rows, 20 at most. It is empty in the list of runs. Treat the text as untrusted: show it as text, never as HTML.
- `rows_done` can pause for a while when phones are busy or unplugged. It never goes down.
- `rows_to_check`: rows that one device has answered and a different one must repeat before they count. When they are all that is left, only another
  device can finish the run.

| Status | Meaning | Comes next |
|---|---|---|
| `quoted` | Priced, not started. Expires after 24 hours | `queued`, `cancelled` |
| `queued` | Started, waiting for a device | `running`, `cancelled` |
| `running` | Rows are being answered | `done`, `failed`, `cancelled` |
| `done` | Every row has an answer | |
| `failed` | Stopped; `error` says why in plain words | |
| `cancelled` | Stopped by the team | |

## Errors

Same shape as the rest of the API: `{"error": "CODE", "detail": "A sentence that can be shown."}`.

| Status | Code | When |
|---|---|---|
| 401 | `SIGN_IN_REQUIRED` | Not signed in. An API key gets 403 with the same code |
| 403 | `SAMPLE_DATA_ONLY` | The file isn't one of our samples |
| 404 | `NOT_FOUND` | No such run, model or team, or it belongs to someone else |
| 409 | `NOT_READY` | Results asked for before `done`, or a start or cancel that no longer fits the status |
| 413 | `TOO_LARGE` | Over 2 MB |
| 422 | `ROWS_INVALID` | No header, wrong column, no rows, or too many |
| 429 | `RATE_LIMITED` | The team has 10 open runs. Finish or cancel one first |
| 503 | `DEVICES_UNAVAILABLE` | The device service is down. Nothing is lost; try again |

## Trying it

Needs Node 20 or newer, nothing to install.

```bash
node fake/server.mjs                  # http://127.0.0.1:8031, a run takes about a minute
FAKE_RUN_SECONDS=10 node fake/server.mjs
```

Point `ekido-web` at `http://127.0.0.1:8031`. You are signed in as a team called "Fake team". Its answers are made up.
To see each state, change the name of the sample file before uploading it:

| File name contains | What happens |
|---|---|
| `slow` | Stays `queued` for 20 seconds |
| `pause` | Stops moving at 40% for 15 seconds, then goes on |
| `fail` | Fails at 60% |
| `down` | The upload is refused with `DEVICES_UNAVAILABLE` |
