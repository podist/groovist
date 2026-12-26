// SPDX-License-Identifier: MIT
//! groovist's core: the library, metadata and app logic. Knows nothing of Android; the
//! `groovist-ffi` crate exposes it to Kotlin.

pub mod accent;
pub mod art;
pub mod artist_info;
pub mod crash;
pub mod db;
pub mod details;
pub mod edit;
pub mod folders;
pub mod from_path;
pub mod group;
pub mod hash;
pub mod health;
pub mod library;
pub mod lyrics;
pub mod musicbrainz;
pub mod net;
pub mod playlist;
pub mod queue;
pub mod queue_store;
pub mod replaygain;
pub mod restore;
pub mod scan;
pub mod waveform;
pub mod write;

/// The app's version, from the workspace manifest.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_the_manifest_version() {
        assert_eq!(version(), "0.1.0");
    }
}
