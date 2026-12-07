# Contributing to termchat.app

Thank you for helping. termchat.app protects people's conversations, so the rules
below are strict on purpose.

## Rules

1. **No home-made cryptography.** Cryptographic protocols come only from
   vodozemac. Combining primitives into a protocol of our own is not allowed.
   If something needs a primitive or protocol the chosen libraries do not have,
   open an issue first.
2. **Every protocol or security decision** is written up as an ADR in
   `docs/adr/` and waits for the maintainer's approval before any code.
3. **One step at a time.** Say what a change will do before starting it, and
   show what was checked when it is done.
4. **Before every commit:** `cargo fmt --check`,
   `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`. Crypto
   and parsers also need negative tests and fuzzing.
5. **No `unsafe`** (`unsafe_code = "forbid"` in every crate). If it is truly
   needed somewhere, explain why in an issue first.
6. **Secrets** never reach logs, errors or panic messages. Types holding key
   material implement `Zeroize`/`ZeroizeOnDrop` and never print their value in
   `Debug`.
7. **Few dependencies.** Justify every new one in the commit message and check it
   with `cargo deny` and `cargo vet`.
8. **No `unwrap()` or `expect()`** in code that handles outside input. Errors go
   through `Result` and `thiserror`.
9. **Text and documents (ADR-017, ADR-044, ADR-048).** Documents travel as
   opaque bytes. On the desktop and Android a received image may be viewed on
   an explicit tap, decoded only by the engine's Rust decoder with its limits.
   Text may carry Markdown from the ADR-048 subset, parsed only by the engine.
   No HTML, images by URL, previews, thumbnails, opening of files or
   following links.
10. **Promise nothing impossible.** Never write "unbreakable"; describe the
    threat model honestly, metadata leaks included.
11. **Core without IO.** `core` and `proto` do not depend on tokio, the network
    or the file system; the caller reads and writes files.
12. Small commits with clear messages (Conventional Commits).
13. If a requirement is unclear or conflicts with the threat model, ask instead
    of guessing.
14. **No personal data.** No fields for real name, phone, email, birth date,
    location and the like. The nickname exists only inside end-to-end
    encryption. The relay stores nothing but public keys, prekeys and the queue
    of ciphertext.
15. **No reach and no scanning.** No user search, directories, public channels,
    broadcasts or public groups. Message contents are never scanned or filtered,
    neither in the client nor on the relay (ADR-006). Abuse is handled with
    invites, contact requests, limits, blocking and reports.
16. **Everything is a contact.** People, servers and bots reach a user only as
    contacts added with an invite, each with keys and a safety number; a
    group is a few contacts in one room. A feature that needs something else
    to talk to the user (a channel, a bot API, a directory) is a red flag:
    discuss it in an issue first.
17. **No ellipsis on buttons.** Buttons, links and menu items read as plain
    words ("Save", "Forward", "Rename"), in every app. An ellipsis belongs
    only to text that is cut short or to a status that is still going on
    ("connecting…").
18. **Complexity is opt-in.** Anything beyond messaging and notes (AI
    contacts, books and the like) is off until the user turns it on, and
    when it is off it leaves no trace in the interface: no empty tab, no
    idle button, no badge, no banner suggesting it. An update never adds
    something new to the screen of a user who did not ask for it.
    Messaging itself includes emoji, emoji packs, reactions and text
    formatting: they are part of every chat, not separate switches.

## Layout

- `crates/proto`: wire format (postcard), no IO.
- `crates/core`: sessions (vodozemac), encrypted store, no IO.
- `crates/relay`: the relay server (axum, SQLite).
- `crates/engine`: everything a client does besides drawing: transport, Tor,
  app data and its file, passwords (ADR-011).
- `crates/client`: the terminal client (ratatui), a shell over `engine`.
- `crates/ffi`: UniFFI bindings over `engine` for the Android app.
- `android/`: the Android app (Kotlin, Compose; ADR-011).
- `docs/`: threat model, protocol, self-hosting, ADRs.
- `site/`: the project website.

## Android

Needs the Android SDK with the NDK and Command-line Tools (Android Studio's SDK
Manager), the Rust targets and `cargo-ndk`:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk --locked
export ANDROID_NDK_HOME=~/Library/Android/sdk/ndk/<version>
android/build-rust.sh            # the Rust library and its Kotlin bindings
cd android && ./gradlew assembleDebug
```

For a local relay on the emulator: `adb reverse tcp:18080 tcp:18080`, then
`ws://localhost:18080/` in the app.

## Versions

While termchat.app is 0.x, one version covers every part (`Cargo.toml`):

- **minor** (0.2.0, 0.3.0): new features, a new client, protocol or storage
  changes;
- **patch** (0.2.1): fixes only, nothing new to learn.

1.0 comes after an independent security audit. The Android `versionCode` is
`major * 10000 + minor * 100 + patch`, so minor and patch stay below 100.
