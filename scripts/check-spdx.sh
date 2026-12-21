#!/bin/sh
# SPDX-License-Identifier: MIT
# Every source file needs an SPDX header in its first 3 lines (CLAUDE.md): MIT, except under
# the GPL paths below (code that depends on copyleft libraries). There are none yet; add a
# path here together with its cargo deny exception.
set -eu
cd "$(dirname "$0")/.."
gpl_paths=''
failures=$(git ls-files --cached --others --exclude-standard -- '*.rs' '*.kt' '*.kts' '*.sh' '*.xml' '*.yml' |
  while IFS= read -r f; do
    [ -f "$f" ] || continue   # tracked but deleted in the working tree
    want=MIT
    for p in $gpl_paths; do
      case "$f" in ("$p"/*) want=GPL-3.0-or-later ;; esac
    done
    if ! head -n 3 "$f" | grep -qE "^(//|#|<!--) SPDX-License-Identifier: $want( -->)?$"; then
      echo "$f: expected SPDX-License-Identifier: $want"
    fi
  done)
if [ -n "$failures" ]; then
  printf '%s\n' "$failures"
  exit 1
fi
