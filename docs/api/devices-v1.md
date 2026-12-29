# Devices v1: what a phone calls

A phone asks for a small piece of work, does it, sends the answers back and asks again. Nothing connects to the phone.
The message types are in [`core/src/messages.rs`](../../core/src/messages.rs) and the signing in [`core/src/signing.rs`](../../core/src/signing.rs).
The server and the apps use that same code.

## Who may take part

- **Only invited devices.** An invite works once.
- **Only our own sample data.** The server hands out nothing else. A phone can read the rows it is given, so no customer's data goes to phones until that rule is changed on purpose.

## Signing

The app makes an Ed25519 key on the device. Every request carries four headers:

| Header | Value |
|---|---|
| `X-Ekido-Device` | The device ID from joining. For the join request itself: `new` |
| `X-Ekido-Time` | Unix seconds. More than 5 minutes off is refused |
| `X-Ekido-Nonce` | 32 random hex characters. The same one twice is refused |
| `X-Ekido-Signature` | Base64 signature of the text below |

```text
ekido-devices/v1
POST
/v1/work/lease
1798560000
0123456789abcdef0123456789abcdef
<SHA-256 of the body, in hex>
```

There is no password or session token. The server sends `Date`; an app whose clock is wrong corrects itself from it.

## Routes

| Call | Body | Answer |
|---|---|---|
| `POST /v1/devices/join` | `Join` | 201 `Joined` |
| `GET /v1/devices/me` | | 200 `Me`: today, this week and in all |
| `POST /v1/work/lease` | `LeaseRequest` | 200 `Piece`, or 204 when there is nothing to do |
| `POST /v1/work/{piece_id}/result` | `PieceResult` | 200 `{"accepted": true}` |
| `POST /v1/work/{piece_id}/release` | `Release` | 204. The phone gives the piece back early |

After a 204 the app waits: 30 seconds, then longer each time, up to 10 minutes.

## A piece

- **It is small:** a few rows, seconds to a couple of minutes.
- **It has a deadline.** After that it goes to another phone, with a new `lease` number. A late result with the old number gets 409 and earns nothing.
- **Sending the same result twice is safe:** the second time gets the same answer and is not paid again. Asking for work twice is safe too: a phone
  gets the same piece again.
- **A fast phone may hold up to 16 pieces.** It names the ones it has in `held` and gets one more, or 204. A piece it holds but doesn't name was lost on
  the way, and it gets that one again. Each piece keeps its own deadline, result and pay.
- **Every row must be answered,** in the order given, within `max_tokens`. Otherwise the result is refused.
- **The model is checked** against `bytes` and `sha256` before it is loaded.
- **About one piece in five is done twice,** by phones that aren't told. If the two don't agree, a third decides, and
  the odd one out earns nothing. Short answers must be the same in half of the rows. Long ones are worded differently by different chips, so they must
  share enough of their words.
- **Money:** 250 paise for 1,000 short rows, in test money, for each accepted piece.

## When the phone stops

It works only while charging, on Wi-Fi that isn't metered, and with the battery under 40 °C. If one of these changes, or the owner taps pause, the app
stops and releases the piece. The server also refuses a lease when the reported condition doesn't allow work.

## Errors

`{"error": "CODE", "detail": "..."}`: 401 `BAD_SIGNATURE`, 403 `INVITE_INVALID` or `DEVICE_BLOCKED`, 409 `LEASE_ENDED` or `NOT_ALLOWED_NOW`,
422 `RESULT_INVALID` or `REQUEST_INVALID`, 429 `SLOW_DOWN` with `Retry-After`.

## Kinds of work

`bulk` first. Then `check`: phones score rows next to our own checkers, and **their score never decides who is paid**. Then `live`, where our own
server answers if a phone is slow. A phone treats all three the same way.
