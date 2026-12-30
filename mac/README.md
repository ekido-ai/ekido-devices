# Ekido for Mac

The first step of ekido-ai/ekido-internal#230: a Mac joins with an invite code, takes pieces of a bulk run and answers them on its graphics chip.
The client (`windows/src/bulk.rs`) and the engine (`windows/engine/main.cpp`) are the Windows app's, used unchanged.

## Run it

```bash
cmake -S engine -B engine/build -DCMAKE_BUILD_TYPE=Release && cmake --build engine/build --target ekido-engine
export EKIDO_ENGINE_BIN="$PWD/engine/build/ekido-engine"
cargo build --release
target/release/ekido-mac join <invite code>
target/release/ekido-mac work      # a MacBook works only while plugged in
target/release/ekido-mac earned
```

**Join and work with the same build.** The device key is in the login Keychain, and macOS gives it only to the program that put it there. After a
rebuild it asks for your login password: choose Always Allow. If you refuse, the app says to register again, but the key is still there: run it again.

Against the stand-in, use a debug build, because a release build only joins the live service:

```bash
node ../fake/phones.mjs prompts.json model.gguf
export EKIDO_DEVICES_URL=http://127.0.0.1:8030 EKIDO_DATA_DIR=/tmp/ekido-stand-in
cargo run -- join test-invite && cargo run -- work
```

## Where it stands

- Works against the stand-in: joining as `mac`, taking pieces, answering them with Metal, sending the answers, and going on after the service was away.
- A MacBook sends all four readings. It waits when unplugged or at 40 °C and above, and gives the piece in hand back.
- Its answers agree with a phone's and a Windows PC's by the server's own rule (`server/src/agree.rs`), on the 8 rows of
  `windows/engine/test/pieces.json`.
- Not tried yet: the live model, the live service, unplugging or warming up in the middle of a piece.
- Still to do:
  - the window: start, pause, what it is doing, what it earned
  - giving the piece back and stopping the engine when the app is quit
  - several rows at once: the engine answers one at a time
  - a metered network, such as a phone's hotspot: the Mac doesn't notice it and works on
  - staying awake while it has a piece
  - checking the engine's hash before it runs, as the Windows release does
