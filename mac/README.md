# Ekido for Mac

The first step of ekido-ai/ekido-internal#230: a Mac joins with an invite code, takes pieces of a bulk run and answers them on its graphics chip.
The client (`windows/src/bulk.rs`) and the engine (`windows/engine/main.cpp`) are the Windows app's, used unchanged.

## Run it

```bash
cmake -S engine -B engine/build -DCMAKE_BUILD_TYPE=Release && cmake --build engine/build --target ekido-engine
export EKIDO_ENGINE_BIN="$PWD/engine/build/ekido-engine"
cargo run -- join <invite code>
cargo run -- work      # a MacBook works only while plugged in
cargo run -- earned
```

Against the stand-in: `node ../fake/phones.mjs prompts.json model.gguf`, then `EKIDO_DEVICES_URL=http://127.0.0.1:8030` and the code `test-invite`.

## Where it stands

- Works: tests, the engine builds with Metal, joining the stand-in as `mac`.
- The engine answers 16 rows on an M2 on battery with Qwen2.5 0.5B Instruct Q4_K_M: 2048 tokens in 51.4 s, model loading included. Every row ran to the
  128-token limit: this is the untrained base model. Whether its answers match what phones give for the same prompts is not checked.
- Against the stand-in, plugged in: join, three pieces of 16 rows taken and sent, and `earned`. Each piece took 4.2 to 5.1 s (384 to 414 tokens).
  The engine answers one row at a time.
- Use a release build to do real work: a debug build takes about 20 s before each piece to check the model file. A release build ignores
  `EKIDO_DEVICES_URL`, so to use it against the stand-in, join with a debug build first.
- A MacBook sends all four readings, and waits when unplugged or at 40 °C and above. A metered network is not detected on a Mac.
- Not tried yet: the live model, the live service, unplugging or warming up in the middle of a piece.
- Still to do: the window (start, pause, what it is doing, what it earned), and releasing a piece when the app is quit.
