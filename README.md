# groovist

An offline, album-first music player for Android: your own files, played at full
resolution, in a Zune HD / Metro style, with Android Auto. Free software (MIT), distributed
through F-Droid. Early development; nothing to install yet.

The plan is in [`docs/`](docs): requirements, design notes and the development roadmap.

## Layout

- `rust/`: the core (`groovist-core`) and its UniFFI surface for Kotlin (`groovist-ffi`).
  Audio playback comes from [tonearm](https://github.com/podist/tonearm).
- `android/`: the Kotlin shell. `app` is the app; `bindings` builds the Rust library with
  cargo-ndk and generates its Kotlin bindings. Two flavours: `standard`, and `offline`,
  which has no INTERNET permission.
- `scripts/`: the gates (`gates.sh`) and the checks they run; `fdroid-build.sh` builds a
  commit the way F-Droid does.
- `fdroid/`: F-Droid build recipes, one per flavour.
- `src/<flavour>/fastlane/metadata/android/`: each flavour's store listing (title,
  descriptions and icon). fdroidserver looks for a flavour's listing only there, at the repository's
  root; a root `fastlane/` would apply to both apps.

## Building

Needs the Rust toolchain from `rust/rust-toolchain.toml` (rustup installs it), cargo-ndk,
JDK 21, and the Android SDK with the NDK version pinned in `android/bindings/build.gradle.kts`.
Copy `.env.example` to `.env` for the paths.

```sh
./scripts/gates.sh                                  # every check
cd android && ./gradlew :app:installStandardDebug   # install on a device or emulator
```

## Licence

MIT (`LICENSE`). Any part that has to depend on copyleft code will be GPL-3.0-or-later,
with the boundary enforced by `cargo deny`; there is none yet.
