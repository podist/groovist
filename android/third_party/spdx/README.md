<!-- SPDX-License-Identifier: MIT -->
# Standard licence texts (vendored)

The licences screen (OSS-1) shows each library's own licence files. A library that ships none
(some crates; every Maven library) gets the standard text of its licence from here, read by
the bindings module's `rustLicences` task and the app's `androidLicences` task. A build that
needs a text not here fails and names it: add the file then.

- Source: https://github.com/spdx/license-list-data, tag `v3.29.0`, `text/<id>.txt`, unmodified.
  The SPDX License List data is CC0 1.0.
- `scripts/check-vendored.sh` checks them against `SHA256SUMS`.
- To add or update one: download `text/<id>.txt` from a tag, save it as `<id>.txt`, and
  update `SHA256SUMS` (`shasum -a 256 *.txt`) and the tag above.
