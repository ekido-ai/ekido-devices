# Internal v1: what our own Platform calls

These routes start, follow and stop runs, and manage phones. They stay on the private side of the server: the web server must never pass `/internal` on
to the outside. Every call carries `X-Internal-Token`. A wrong or missing token gets 404, as if the route didn't exist.

| Call | Body | Answer |
|---|---|---|
| `POST /internal/invites` | | 201 `{"invite", "expires_in_hours"}`. Shown once: only its hash is kept |
| `GET /internal/devices` | | 200 `{"devices": [...]}`: each phone, when it was last seen, rows accepted and copies rejected |
| `POST /internal/devices/{id}/block` | | 204. Its open work goes to others at once |
| `POST /internal/runs` | `run_id`, `label`, `model`, `max_tokens`, `prompts` | 200, the run. Sending the same `run_id` twice gives one run |
| `GET /internal/runs/{id}` | | 200 `{"run_id", "status", "rows_total", "rows_done", "error"}` |
| `GET /internal/runs/{id}/answers?limit=` | | 200 `{"answers": [{"index", "answer"}]}`, in order, finished rows only |
| `POST /internal/runs/{id}/cancel` | | 200, the run. Finished rows are kept |

- **Statuses:** `running`, then `done`, `failed` or `cancelled`. A run that isn't finished after 24 hours fails.
- **Limits:** 5,000 rows, 8 KB for each prompt, 512 tokens for each answer.
- **`label` is shown to phone owners,** so it is never a customer's text or name.
- **Only sample rows:** the service has a list with the SHA-256 of every prompt that may go to a phone. One prompt outside the list refuses the whole
  run with `NOT_SAMPLE_DATA`, and nothing of it is kept.
- **Money:** the service counts what each phone earned. The Platform keeps the ledger.

## Settings

| Name | Value |
|---|---|
| `DATABASE_URL` | Its own Postgres login and schema |
| `EKIDO_DEVICES_INTERNAL_TOKEN` | 32 characters or more. It doesn't start without one |
| `EKIDO_DEVICES_SAMPLES` | The file with the list: one SHA-256 per line |
| `EKIDO_DEVICES_ADDR` | `127.0.0.1:8030` unless set |

## Tests

Most tests need a Postgres. They run in CI, and on your machine when `EKIDO_DEVICES_TEST_DATABASE_URL` is set
(for example `postgresql://postgres:test@127.0.0.1:5432/postgres`). Each test makes its own schema.
