# Ekido for iPhone

The first version (ekido-ai/ekido-internal#229): sign in with the six digits or the link from the email, see and follow your team's jobs, ask a finished
model, see what your phones and computers earned, and delete your account. In English and Hindi. It talks to `https://ekido.xyz`.

## Run it

Xcode 16 or newer. Open `Ekido.xcodeproj`. For a real iPhone, choose your Apple ID under *Signing & Capabilities → Team*, then press Run. With a free account
the app works for seven days, then has to be installed again.

The bundle ID is `xyz.ekido.app.dev`, so that a free account doesn't take `xyz.ekido.app`.

## Tests

```bash
xcodebuild test -project Ekido.xcodeproj -scheme Ekido -destination "platform=iOS Simulator,name=iPhone 18 Pro"
```

GitHub runs them for every change under `ios/`, builds the app for a real iPhone, and fails when a word has no Hindi.

A debug build in the simulator can talk to a stand-in instead of the real site: `SIMCTL_CHILD_EKIDO_SITE=http://127.0.0.1:8040 xcrun simctl launch booted xyz.ekido.app.dev`.

## Words

They are in `Ekido/Localizable.xcstrings`, the same as in the Android app and on the site. The server speaks English, so its tasks and refusals are there by
their code, such as `task.review-sentiment` or `error.JOB_RUNNING`. A code that isn't there is shown in the server's own words.
