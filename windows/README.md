# Ekido for Windows

A small app around the signed provider kit in [`ekido-workers/provider-kit`](https://github.com/ekido-ai/ekido-workers/tree/main/provider-kit).
Someone with a gaming PC installs it, and the PC earns when nobody is using it. No terminal, no commands to copy.

It is a native Windows app in Rust, drawn with [GPUI](https://gpui.rs): no web view. The first version builds a per-user NSIS installer (`Ekido-Setup.exe`) in CI, though it has not yet been installed and tested on a clean PC or seen training a job end to end there. Training earnings come from the kit's `account.ps1 earnings` command when present; bulk earnings come from the bulk server's `/v1/devices/me` endpoint. This page is what the first version must do.

## First version

1. **Install.** One installer. On first start the app downloads the kit, checks its signature, and runs the kit's `setup.ps1`, showing progress.
2. **Start.** One button joins the network, by running the kit's `join.ps1` and watching it. It shows whether the PC is ready or working.
3. **Pause while gaming.** The GPU is free within seconds of a game starting, without a click. A job in progress moves to another device from its last checkpoint. Work starts again when the game ends.
4. **Earnings.** Today and in all. It's test money, and the app says so.
5. **The customer side, in the app, in English or Hindi.** Team, API keys, plan, invoices and your data are there too. Sign in with an emailed link, ask the assistant, train a model, follow the job, download it and ask it questions. Personal details are removed from a training file on the PC before upload. The one thing outside the app is payment: Razorpay's checkout needs a browser, so the app serves that page from the PC itself.

Closing the window keeps the app in the tray. Quitting from the tray stops the work and leaves nothing running.

## Must not break

- **Check the kit's signature before running anything from it.** The owner's public key is built into the app; it isn't downloaded with the kit. A kit that fails the check is deleted from the download folder and never run.
- **One copy at a time.** A second launch shows the first window, so one PC never runs two agents with one wallet.
- **The device key stays where the kit puts it** (`~/.ekido/provider.key`). Never show it, log it or send it.
- **The sign-in session is sealed to the Windows user** and sent only to `ekido.xyz`.
- **Stop only what the app started,** by process ID, children included. Never by program name.
- **No PC details on a public page.** Not the owner's name either.

## Done when

A teammate installs it on a PC that never had Ekido, that PC trains one job on the test network, and it pauses by itself when a game starts. Shown live.

## Run it

Needs Rust, the Microsoft C++ build tools and the Windows SDK (GPUI compiles its shaders with the SDK's `fxc.exe`). The first build takes a long while and a few GB of disk.

```powershell
cargo run --manifest-path windows/Cargo.toml
```

Windows shows an "unknown publisher" warning for `Ekido-Setup.exe` until we have a signing certificate.
