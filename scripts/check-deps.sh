#!/bin/sh
# SPDX-License-Identifier: MIT
# Crate boundaries: only groovist-ffi may depend on groovist-core, and nothing may depend on
# groovist-ffi. Covers every dependency kind on every target.
set -eu
cd "$(dirname "$0")/../rust"
status=0

check() { # crate, allowed dependents (space-separated)
  # Fails loudly if the crate doesn't exist, so a rename can't make this pass vacuously.
  if ! tree=$(cargo tree --workspace --locked --target all -e normal,build,dev \
      -i "$1" --depth 1 --prefix none); then
    echo "cargo tree failed for $1"; exit 1
  fi
  for d in $(printf '%s\n' "$tree" | tail -n +2 | awk '{print $1}' | sort -u); do
    case " $2 " in
      (*" $d "*) ;;
      (*) echo "$d must not depend on $1"; status=1 ;;
    esac
  done
}

check groovist-core "groovist-ffi"
check groovist-ffi ""
exit $status
