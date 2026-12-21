#!/bin/sh
# SPDX-License-Identifier: MIT
# The NDK version is pinned in Gradle, CI and both F-Droid recipes; they must agree.
set -eu
cd "$(dirname "$0")/.."
gradle=$(sed -n 's/^ *ndkVersion = "\(.*\)"/\1/p' android/bindings/build.gradle.kts)
ci=$(sed -n 's/^ *NDK_VERSION: "\([^"]*\)".*/\1/p' .github/workflows/ci.yml)
status=0
for recipe in fdroid/*.yml; do
  fdroid=$(awk '$1 == "ndk:" { v = $2 } END { print v }' "$recipe")
  if [ -z "$gradle" ] || [ "$gradle" != "$ci" ] || [ "$gradle" != "$fdroid" ]; then
    echo "NDK versions differ: gradle=${gradle:-?} ci=${ci:-?} $recipe=${fdroid:-?}"
    status=1
  fi
done
exit $status
