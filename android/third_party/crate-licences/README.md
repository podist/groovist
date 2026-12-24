<!-- SPDX-License-Identifier: MIT -->
# Crates' licence files (vendored)

For the licences screen (OSS-1): the licence files of the crates linked into groovist that
publish none in their package, taken unmodified from each one's repository, and the Rust
standard library's. The bindings module's `rustLicences` task shows a crate's files from
`<crate>/` here when its package has none, and fails when a crate would get a template text
instead (the standard MIT text's `<year>` line): add its files here then.

| Folder | Source |
| --- | --- |
| `lofty`, `ogg_pager` | https://github.com/Serial-ATA/lofty-rs, tag `0.26.0`: `LICENSE-MIT`, `LICENSE-APACHE` |
| `ndk`, `ndk-sys` | https://github.com/rust-mobile/ndk, tag `ndk-0.9.0`: `LICENSE-MIT`, `LICENSE-APACHE` |
| `wsola` | https://github.com/jhheider/pdcst, commit `f9bd674`: `LICENSE` (Apache-2.0, the repository's only licence file; the crate declares MIT) |
| `rust-std` | https://github.com/rust-lang/rust, tag `1.100.1`: `COPYRIGHT`, `LICENSE-MIT`, `LICENSE-APACHE` |

`scripts/check-vendored.sh` checks them against `SHA256SUMS`. To add one: copy its files
into `<crate>/`, add a row above, and regenerate `SHA256SUMS` from this folder with
`find . -type f -not -name SHA256SUMS -not -name README.md | sort | xargs shasum -a 256 > SHA256SUMS`.
