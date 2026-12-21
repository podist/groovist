// SPDX-License-Identifier: MIT
//! The UniFFI surface Kotlin calls (the only bridge to Rust). Thin: each function hands
//! straight to `groovist-core`.

uniffi::setup_scaffolding!();

/// The app's version.
#[uniffi::export]
#[must_use]
pub fn version() -> String {
    groovist_core::version().to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_matches_core() {
        assert_eq!(super::version(), groovist_core::version());
    }
}
