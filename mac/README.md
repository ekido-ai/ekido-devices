# Ekido for Mac

ekido-ai/ekido-internal#230: a Mac joins with an invite code, takes pieces of a bulk run, answers them on its graphics chip and shows what it
earned. It needs macOS 13.3 or newer, and Apple's own chip. Only an M2 with macOS 26 was tried.

The client (`windows/src/bulk.rs`), the engine (`windows/engine/main.cpp`), the colours, the text box and the Hindi are the Windows app's, so
there is one copy of each. The Mac's own parts are the window (`src/ui.rs`), the work loop (`src/worker.rs`), its power, heat and network
(`src/mac.rs`, `src/network.rs`), what other programs need (`src/load.rs`) and what it keeps in the Keychain (`src/platform.rs`).

## Build and open it

Needs Rust, CMake and Xcode's command line tools.

```bash
./bundle.sh
open target/Ekido.app
```

This app only talks to the live service. The same from a terminal:

```bash
target/Ekido.app/Contents/MacOS/ekido-mac join      # asks for the invite code; then: work, earned
```

**Join with the build you keep.** The device key is in the login Keychain, and macOS gives it only to the program that put it there. After a
rebuild it asks for your login password: choose Always Allow. If you refuse, nothing is lost: press Start and it asks again.

## Try it without the live service

A debug build may use the stand-in, which pays every answer:

```bash
cmake -S engine -B engine/build -DCMAKE_BUILD_TYPE=Release && cmake --build engine/build --target ekido-engine
node ../fake/phones.mjs prompts.json model.gguf        # in another terminal
export EKIDO_DEVICES_URL=http://127.0.0.1:8030 EKIDO_DATA_DIR=/tmp/ekido-stand-in EKIDO_ENGINE_BIN="$PWD/engine/build/ekido-engine"
cargo run                                              # the invite code is test-invite
```

`cargo test` draws the window in all its states without a screen; `EKIDO_PICTURES=<folder>` keeps the pictures. With the stand-in running,
`cargo test -- --ignored an_owner` joins, starts, earns, pauses and quits by clicking in the window.

## Where it stands

- On 31 December 2026 an M2 answered 240 rows on the live service in two minutes, after it had fetched the model.
- It works only while plugged in, on a network that isn't metered (a hotspot, or Low Data Mode), below 40 °C, and while macOS doesn't call the Mac
  hot. A MacBook that can't read its battery's charge or temperature doesn't work either.
- Your own programs come first. It stops when others use more than 30% of the graphics chip's time or more than 60% of the cores' for about eight
  seconds, and goes on when that has been over for 30 seconds. Drawing the screen doesn't count. An export that only uses the video chip isn't
  noticed, and isn't slowed down by the work either.
- When it has to stop, the piece in hand goes back at once with the real reason, also when you pause or quit. It looks again before every try to send
  the answers. Only a lost network doesn't stop it: the answers wait for the network as long as the piece's time runs.
- While it has a piece the Mac doesn't fall asleep. The display may.
- Finished answers that the server didn't get are kept in the Keychain and sent after the next start. After a crash or a Force Quit the engine stops
  by itself, and the server gives the Mac the same piece again when it asks, or somebody else when the piece's time is over.
- Its answers agree with a phone's and a Windows PC's by the server's own rule (`server/src/agree.rs`), on the 8 rows of
  `windows/engine/test/pieces.json`. GitHub checks that for every change, on a virtual Mac whose graphics chip can do less than a real one.
- Not tried yet: a real hotspot, unplugging or warming up in the middle of a piece, a Mac without a battery.
- Still to do: several rows at once (the engine answers one at a time), hosting, training.

## Giving it to others

`bundle.sh` signs the app for the Mac that built it. Another Mac refuses it until it is signed with a Developer ID and checked by Apple
("notarized"). That check is automatic, isn't a review by Apple's store, and is in the yearly fee.

- It needs the [Apple Developer Program](https://developer.apple.com/help/account/membership/program-enrollment/): 99 USD a year. As a company it
  also needs a D-U-N-S number and somebody who may sign for the company. In India you can only enroll in the Apple Developer app.
- Only the Account Holder can make the [certificate](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/).
- Then, for each version: sign with it instead of `-` and with `--timestamp`, `xcrun notarytool submit`, `xcrun stapler staple`
  ([Apple's rules](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)). The app already runs with
  the hardened runtime that Apple asks for.
