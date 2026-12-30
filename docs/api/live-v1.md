# Live v1: a device answers questions to a hosted model

**Proposed on 30 December 2026. Nothing here is built yet.** It says how a PC or a phone can answer a question while the person who asked is waiting,
and how our own server steps in when the device is slow or gone. Signing, joining and errors are the ones in [`devices-v1.md`](devices-v1.md).

## Who may take part, and with what

- **Invited devices only.**
- **Our own sample questions only.** A device's owner could read a question. So the server hands a question to a device only if its text is on the
  sample list, as for bulk runs. Every other question goes to our own server, always. This changes only on purpose, by a decision of its own.
- **Test money only.**

## The way of a question

```mermaid
sequenceDiagram
  participant C as Customer
  participant G as ekido-inference
  participant D as ekido-devices
  participant P as PC
  participant E as Our own engine
  P->>D: I have model M loaded, give me live work (waits up to 25 s)
  C->>G: question, with an API key
  G->>G: key, limits, reservation (as today)
  G->>D: question for model M, answer within the time
  D->>P: the question
  P->>D: signed answer
  D->>G: answer
  G->>C: answer
  Note over G,E: no free device, too slow, or an error: our own engine answers
```

Nothing connects to the device. It asks, and the server keeps the request open until there is a question.

## What a device calls

`POST /v1/work/lease`, with two new fields:

| Field | Meaning |
|---|---|
| `live` | SHA-256 of the model that is **loaded and ready**. Without it, the device never gets a live question |
| `wait_seconds` | 0 to 25. How long the server may keep the request open. 0 when it is left out, as today |

The answer is a `Piece` with `"kind": "live"`, one row and a `deadline_seconds` of a few seconds. The device answers it **before** anything else it
holds. The result goes to `POST /v1/work/{piece_id}/result`, as always.

- One question at a time for each device.
- A device that stops, for a game or because its owner says so, simply doesn't ask again. If it holds a question, it releases it at once.
- A question that isn't answered in time is gone. A late result gets 409 `LEASE_ENDED` and earns nothing.

## What our gateway calls

`POST /internal/live`, with `X-Internal-Token`:

```json
{"question_id": "uuid", "model_sha256": "...", "prompt": "the finished prompt", "max_tokens": 128, "wait_ms": 4000}
```

| Answer | Meaning |
|---|---|
| 200 `{"text", "tokens", "milliseconds"}` | A device answered in time |
| 204 | No free device, not a sample question, or the time is up. Our own engine answers |

The gateway asks a device only for `temperature` 0, because only then can an answer be checked. Whatever goes wrong here, the customer still gets an
answer from our own engine. They pay the same and are never told less than what happened: the answer says `"served_by": "device"` or `"ekido"`.

## Checked, paid, proven

- **Signed:** the device signs its answer, and the server keeps exactly what was signed.
- **Checked:** about one question in five is answered by our own engine too, after the customer has the answer. The two are compared with the same
  rule as in a bulk run. If they don't agree, that question isn't paid. Three in a row, and the device gets no live questions for a day.
- **Paid:** only for an answer that was used. Not for waiting. The price is **not decided**.
- **Proven:** once a day, all paid live answers of one model become one run, with the same `terms_hash` and `verdict_hash` as a bulk run, and go to the
  chain the same way.

## Ways this can go wrong

| What | What happens |
|---|---|
| The PC is switched off with a question in hand | The time runs out and our engine answers. The customer waits up to `wait_ms` longer |
| A device takes questions and answers nonsense | One in five is checked, three misses stop it. Until then a customer can get a bad answer. That is why only sample questions go out |
| A device answers nothing, to slow us down | After two questions without an answer it gets no live questions for an hour |
| Many questions at once | Those without a free device go to our engine, which has its own limits |
| The device service is down | The gateway doesn't wait for it: a refused connection counts as 204 |

## Not decided

1. The price of a live answer.
2. `wait_ms`: 4 seconds is a guess until we have measured a PC.
3. How a customer's own questions could ever go to a device. It needs their consent, and more than the rules above.
