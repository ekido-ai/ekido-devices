<img src="https://raw.githubusercontent.com/ekido-ai/.github/main/profile/banner.svg" alt="Ekido: train on spare GPUs, pay only for what works" width="100%">

# ekido-devices

**Lets phones and gaming PCs do small pieces of AI work while their owners aren't using them.**

[![CI](https://github.com/ekido-ai/ekido-devices/actions/workflows/ci.yml/badge.svg)](https://github.com/ekido-ai/ekido-devices/actions/workflows/ci.yml)
![Licence](https://img.shields.io/badge/licence-all%20rights%20reserved-131E29)
![Language](https://img.shields.io/badge/language-Rust-FE5000)

Status: early. The service can hand out work, compare copies and count earnings, and its tests pass against a real Postgres. It is not running anywhere yet, the Android app isn't written, and no phone has done any work through it.

## What is here

| Path | Contents | State |
| --- | --- | --- |
| `docs/api/devices-v1.md` | What a phone calls: ask for a piece, send the answers | Written |
| `docs/api/bulk-runs-v1.md` | What the website calls to run a model over a file | Written |
| `core/` | Shared Rust code: signing, messages, file checks | Works |
| `server/` | The service that hands out the pieces (port 8030) | Only says it is up |
| `fake/` | A stand-in for the bulk-run routes, for building the website | Works |
| `windows/` | The Windows app | A window that opens |
| `android/` | The Android app | Not started |

## How it works

```mermaid
flowchart LR
  web[ekido-web] --> platform[ekido-platform]
  platform --> devices[ekido-devices]
  phone[Android phone] -->|asks for a piece| devices
  phone -->|signed answers| devices
  pc[Windows app] --> kit[provider kit]
  kit --> coord[ekido-coordinator]
  style devices fill:#FE5000,stroke:#131E29,color:#FFFFFF
```

A phone works only while it charges, on Wi-Fi and cool. A piece that isn't finished in time goes to another phone, and each piece is paid once.
For now only invited devices take part, only with our own sample data, and only with test money.

## Try it

```bash
node fake/server.mjs     # the bulk-run API with made-up answers, http://127.0.0.1:8031
cargo run -p ekido-devices
```

## Tests

Matches `.github/workflows/ci.yml`:

```bash
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
node --test fake/*.test.mjs
```

The Windows app is its own Cargo workspace; run the same commands in `windows/src-tauri`.

## Related repositories

| Repository | Role |
| --- | --- |
| [ekido-core](https://github.com/ekido-ai/ekido-core) | Shared library, API contract, and evidence (Python) |
| [ekido-coordinator](https://github.com/ekido-ai/ekido-coordinator) | Job scheduling, recovery, checkpoints, and settlement (Python) |
| [ekido-platform](https://github.com/ekido-ai/ekido-platform) | Accounts, teams, API keys, quotes, and test-mode payments (Python) |
| [ekido-workers](https://github.com/ekido-ai/ekido-workers) | Provider agent, training runtime, verifier, and provider kit (Python) |
| [ekido-inference](https://github.com/ekido-ai/ekido-inference) | Model serving gateway (Rust) |
| [ekido-web](https://github.com/ekido-ai/ekido-web) | Web app and in-browser PII remover (TypeScript, Rust/Wasm) |
| [ekido-contracts](https://github.com/ekido-ai/ekido-contracts) | Escrow, provider registry, and proof anchor contracts (Solidity) |
| [ekido-infra](https://github.com/ekido-ai/ekido-infra) | Deployment configs, end-to-end tests, and operations runbook |
| [.github](https://github.com/ekido-ai/.github) | Organisation profile |

## Contributing

Open a pull request using `.github/pull_request_template.md`. The team reviews first, then Piyush. Merging does not deploy to live: promotions are managed in [ekido-infra](https://github.com/ekido-ai/ekido-infra).

## Licence

All rights reserved. See [`LICENSE`](LICENSE).
