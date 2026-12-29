# Ekido for Windows

A small app around the signed provider kit in [`ekido-workers/provider-kit`](https://github.com/ekido-ai/ekido-workers/tree/main/provider-kit).
Someone with a gaming PC installs it, and the PC earns when nobody is using it. No terminal, no commands to copy.

What is here now is only a window that opens. This page is what the first version must do.

## First version

1. **Install.** One installer. On first start the app downloads the kit, checks its signature, and runs the kit's `setup.ps1`, showing progress.
2. **Start.** One button joins the network, by running the kit's `join.ps1` and watching it. It shows whether the PC is ready or working.
3. **Pause while gaming.** The GPU is free within seconds of a game starting, without a click. A job in progress moves to another device from its last checkpoint. Work starts again when the game ends.
4. **Earnings.** Today and in all. It's test money, and the app says so.

Closing the window keeps the app in the tray. Quitting from the tray stops the work and leaves nothing running.

## Must not break

- **Check the kit's signature before running anything from it.** The owner's public key is built into the app; it isn't downloaded with the kit. A kit that fails the check is deleted from the download folder and never run.
- **The window can't run commands.** It calls the few functions in `src-tauri/src/main.rs`. Don't add Tauri's shell or file permissions to `capabilities/default.json`.
- **The device key stays where the kit puts it** (`~/.ekido/provider.key`). Never show it, log it or send it.
- **Stop only what the app started,** by process ID, children included. Never by program name.
- **No PC details on a public page.** Not the owner's name either.

## Done when

A teammate installs it on a PC that never had Ekido, that PC trains one job on the test network, and it pauses by itself when a game starts. Shown live.

## Run it

Needs Rust and the Microsoft C++ build tools. WebView2 is already part of Windows 11.

```powershell
cargo run --manifest-path windows/src-tauri/Cargo.toml
```

To make the installer: `cargo install tauri-cli --version "^2" --locked`, then `cargo tauri build` in `windows/`.
Windows shows an "unknown publisher" warning for it until we have a signing certificate.
