#!/bin/sh
# SPDX-License-Identifier: MIT
# What the APK ships from Maven (PRV-1, OSS-2): the release runtime classpath of both
# flavours. A known Play services, analytics, crash-reporting, advertising or attribution
# group fails with its reason; any other group not on the allowlist fails too, so a new
# dependency is reviewed (its licence included) before it ships. cargo deny covers Rust.
set -eu
cd "$(dirname "$0")/../android"

# group-prefix|reason. Checked first, so an allowed prefix (androidx.) can't let them in.
denied='com.google.android.gms|Google Play services (OSS-2)
com.google.firebase|Firebase (OSS-2, PRV-1)
com.google.android.play|Google Play libraries (OSS-2)
com.google.android.ump|Google consent SDK, advertising (PRV-1)
com.google.android.ads|advertising (PRV-1)
androidx.ads|advertising ID (PRV-1)
com.crashlytics|crash reporting (PRV-1)
io.sentry|crash reporting (PRV-1)
com.bugsnag|crash reporting (PRV-1)
ch.acra|crash reporting (PRV-1)
com.instabug|crash reporting (PRV-1)
com.newrelic|analytics (PRV-1)
com.datadoghq|analytics (PRV-1)
com.mixpanel|analytics (PRV-1)
com.amplitude|analytics (PRV-1)
com.segment|analytics (PRV-1)
com.flurry|analytics (PRV-1)
com.facebook|analytics, advertising (PRV-1)
com.appsflyer|attribution (PRV-1)
com.adjust|attribution (PRV-1)
io.branch|attribution (PRV-1)
com.onesignal|push and analytics (PRV-1)'

# group (exact, or a prefix ending in '.')|licence. Add a group only after checking it.
allowed='androidx.|Apache-2.0
org.jetbrains.kotlin|Apache-2.0
org.jetbrains.kotlinx|Apache-2.0
org.jetbrains|Apache-2.0 (annotations)
com.google.guava|Apache-2.0
org.jspecify|Apache-2.0
net.java.dev.jna|Apache-2.0 OR LGPL-2.1-or-later (used under Apache-2.0)'

tree=$(mktemp)
trap 'rm -f "$tree"' EXIT
for flavour in standard offline; do
  # Its own command, so a failing Gradle run stops the check (set -e) instead of hiding in a pipe.
  ./gradlew -q :app:dependencies --configuration "${flavour}ReleaseRuntimeClasspath" >> "$tree"
done
groups=$(grep -oE '[A-Za-z0-9_.-]+:[A-Za-z0-9_.-]+:' "$tree" | cut -d: -f1 | sort -u)
if [ -z "$groups" ]; then
  echo "no dependencies resolved: the check would pass vacuously"
  exit 1
fi

matches() { # group, prefix: a prefix ending in '.' matches below it, otherwise exactly
  case $2 in
    (*.) case $1 in ("$2"*) return 0 ;; esac ;;
    (*) [ "$1" = "$2" ] && return 0 ;;
  esac
  return 1
}

status=0
for g in $groups; do
  reason=$(printf '%s\n' "$denied" | while IFS='|' read -r prefix why; do
    case $g in ("$prefix" | "$prefix".*) echo "$why"; break ;; esac
  done)
  if [ -n "$reason" ]; then
    echo "$g: not allowed: $reason"; status=1; continue
  fi
  ok=$(printf '%s\n' "$allowed" | while IFS='|' read -r prefix _; do
    if matches "$g" "$prefix"; then echo yes; break; fi
  done)
  if [ -z "$ok" ]; then
    echo "$g: not on the allowlist in scripts/check-android-deps.sh (check its licence and what it does)"
    status=1
  fi
done
exit $status
