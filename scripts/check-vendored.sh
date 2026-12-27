#!/bin/sh
# SPDX-License-Identifier: MIT
# Vendored files must stay byte-identical to the upstream release they record.
set -eu
cd "$(dirname "$0")/.."

# The Selawik font: the upstream 1.01 files, renamed only.
fonts=android/app/third_party/selawik
if ! (cd "$fonts" && shasum -a 256 -c --quiet SHA256SUMS); then
  echo "the Selawik fonts differ from upstream $(cat "$fonts/VERSION"); see $fonts/README.md"
  exit 1
fi

# The standard licence texts: SPDX's license-list-data, unmodified.
texts=android/third_party/spdx
if ! (cd "$texts" && shasum -a 256 -c --quiet SHA256SUMS); then
  echo "the licence texts differ from SPDX's; see $texts/README.md"
  exit 1
fi

# Crates' licence files: each upstream's, unmodified.
crates=android/third_party/crate-licences
if ! (cd "$crates" && shasum -a 256 -c --quiet SHA256SUMS); then
  echo "the crates' licence files differ from upstream; see $crates/README.md"
  exit 1
fi
