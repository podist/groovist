// SPDX-License-Identifier: MIT
//! Generates the Kotlin bindings. Run by Gradle; needs `--features bindgen`.

fn main() {
    uniffi::uniffi_bindgen_main();
}
