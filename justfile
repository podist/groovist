# SPDX-License-Identifier: MIT
# Common developer commands. `just` lists them. Needs https://just.systems (`brew install
# just`, `cargo install just`). The recipes are thin: the scripts and tools do the work.

set dotenv-load := true

# List the recipes.
default:
    @just --list

# Every branch close-out gate (CLAUDE.md); stops at the first failure.
gates:
    ./scripts/gates.sh

# Rust tests.
test *args:
    cd rust && cargo test --workspace {{args}}

# Format Rust and Kotlin.
fmt:
    cd rust && cargo fmt --all
    cd android && ./gradlew ktlintFormat

# Build and install the debug app (standard flavour) on the connected device or emulator.
install:
    cd android && ./gradlew :app:installStandardDebug

# Start the app on the device.
run: install
    adb shell am start -n io.github.groovist.app/.MainActivity

# The app's log (its process only).
logcat:
    adb logcat --pid=$(adb shell pidof io.github.groovist.app)

# Build a commit the way F-Droid does, in Docker (~25 min). Output: build/fdroid/.
fdroid ref="HEAD" app="io.github.groovist.app":
    ./scripts/fdroid-build.sh {{ref}} {{app}}
