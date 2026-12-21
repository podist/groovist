#!/bin/sh
# SPDX-License-Identifier: MIT
# Runs every branch close-out gate (CLAUDE.md) and stops at the first failure. Each gate's
# own exit status decides; output goes to build/gates/<gate>.log and only a summary line is
# printed, so no pipe can hide a failure.
set -eu
cd "$(dirname "$0")/.."
root=$(pwd)
logs=$root/build/gates
mkdir -p "$logs"
[ -f .env ] && { set -a; . ./.env; set +a; }

gate() { # name, dir, command...
  name=$1; dir=$2; shift 2
  if (cd "$dir" && "$@") > "$logs/$name.log" 2>&1; then
    printf 'ok    %s\n' "$name"
  else
    printf 'FAIL  %s (see build/gates/%s.log)\n' "$name" "$name"
    tail -30 "$logs/$name.log"
    exit 1
  fi
}

gate spdx . ./scripts/check-spdx.sh
gate deps . ./scripts/check-deps.sh
gate vendored . ./scripts/check-vendored.sh
gate ndk . ./scripts/check-ndk.sh
gate fmt rust cargo fmt --all --check
gate clippy rust cargo clippy --workspace --all-targets --locked -- -D warnings
gate test rust cargo test --workspace --locked
gate deny rust cargo deny check
gate coverage rust cargo llvm-cov --workspace --locked
# Android-only code is only compiled, and so only linted, here.
for abi in arm64-v8a armeabi-v7a x86_64; do
  gate "android-clippy-$abi" rust cargo ndk -t "$abi" --platform 31 clippy --workspace --locked -- -D warnings
done
gate android-deps . ./scripts/check-android-deps.sh
# Release too: it's what F-Droid ships, and only it runs R8 with the JNA/UniFFI keep rules.
# The app has flavors, so its unit tests are per flavor; testDebugUnitTest only reaches bindings.
gate gradle android ./gradlew ktlintCheck lint testDebugUnitTest testStandardDebugUnitTest testOfflineDebugUnitTest assembleDebug assembleRelease
# Inside rust/, so the pinned toolchain (and its llvm-tools) reads the profile.
gate uncovered rust cargo llvm-cov report --show-missing-lines

passed=$(grep -h '^test result' "$logs/test.log" | awk '{s += $4} END {print s}')
failed=$(grep -h '^test result' "$logs/test.log" | awk '{s += $6} END {print s}')
lines=$(grep '^TOTAL' "$logs/coverage.log" | awk '{print $10}')
echo "tests: $passed passed, $failed failed; line coverage: $lines"
sed -n '/^Uncovered Lines:/,$p' "$logs/uncovered.log"
