#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# The backup and restore test every release runs (BAK-7), on the device adb talks to (set
# ANDROID_SERIAL to pick one): an Auto Backup with bmgr, an uninstall, a reinstall, and a
# check that userdata.db came back byte for byte. Needs a debug build (run-as reads the file)
# with some data in it: a playlist or two, a queue.
#
# Then, by hand: open groovist. It asks for the music folders again ("your library was
# restored"); pick them, tap done, and the match report should find every playlist entry.
#
#   scripts/test-backup.sh [path/to/app.apk]
set -euo pipefail

pkg=io.github.groovist.app
apk=${1:-android/app/build/outputs/apk/standard/debug/app-standard-debug.apk}
[ -f "$apk" ] || { echo "no APK at $apk" >&2; exit 1; }

hash() { adb shell run-as "$pkg" sha256sum files/userdata.db | cut -d' ' -f1; }

adb shell bmgr enable true >/dev/null
# Started and left, not force-stopped: Android doesn't back up a stopped app.
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 3
adb shell input keyevent HOME
sleep 2
out=$(adb shell bmgr backupnow "$pkg")
echo "$out"
if ! grep -q "$pkg with result: Success" <<<"$out"; then
    echo "FAIL: the backup didn't run" >&2
    exit 1
fi
# The backup shut the app down, so the file holds still from here.
before=$(hash)

adb uninstall "$pkg" >/dev/null
adb install "$apk" >/dev/null
after=$(hash)
if [ "$before" != "$after" ]; then
    echo "FAIL: userdata.db came back different ($before before, $after after)" >&2
    exit 1
fi
echo "ok: userdata.db restored byte for byte ($after)"
echo "now open groovist: it should ask for the music folders again"
