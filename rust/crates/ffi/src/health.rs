// SPDX-License-Identifier: MIT
//! Library health (HLT-1) and its merge fix (HLT-2).

use std::collections::HashMap;

use groovist_core::health;
use groovist_core::library::AlbumSort as CoreSort;

use crate::edit::FileWrites;
use crate::{AlbumTile, App, AppError};

/// The library's health: the albums each issue affects.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LibraryHealth {
    pub no_year: Vec<AlbumTile>,
    /// Each set should be one album: it merges under one album artist.
    pub artist_splits: Vec<Vec<AlbumTile>>,
    /// Each set is one album's discs, in order: it merges by numbering them.
    pub split_discs: Vec<Vec<AlbumTile>>,
    pub duplicates: Vec<Vec<AlbumTile>>,
    pub no_art: Vec<AlbumTile>,
    pub no_track_number: Vec<AlbumTile>,
    /// How many tracks [`Self::no_track_number`]'s albums have with no number.
    pub tracks_without_number: u32,
}

/// What a merge would do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Merge {
    /// Every track gets this album artist.
    AlbumArtist { name: String },
    /// The albums become discs 1, 2, … in this order.
    Discs { albums: Vec<i64> },
}

impl From<health::Merge> for Merge {
    fn from(m: health::Merge) -> Self {
        match m {
            health::Merge::AlbumArtist(name) => Self::AlbumArtist { name },
            health::Merge::Discs(albums) => Self::Discs { albums },
        }
    }
}

#[uniffi::export]
impl App {
    /// The library's health (HLT-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn library_health(&self) -> Result<LibraryHealth, AppError> {
        let (h, sections) = {
            let db = self.db();
            (db.health()?, db.albums(CoreSort::Title, true)?)
        };
        let tiles: HashMap<i64, AlbumTile> = sections
            .into_iter()
            .flat_map(|s| s.albums)
            .map(|a| (a.id, self.tile(a)))
            .collect();
        let list = |ids: &[i64]| ids.iter().filter_map(|id| tiles.get(id).cloned()).collect();
        let sets = |sets: &[Vec<i64>]| {
            sets.iter()
                .map(|s| list(s))
                .filter(|s: &Vec<AlbumTile>| s.len() > 1)
                .collect()
        };
        let numbered: Vec<i64> = h.no_track_number.iter().map(|(id, _)| *id).collect();
        Ok(LibraryHealth {
            no_year: list(&h.no_year),
            artist_splits: sets(&h.artist_splits),
            split_discs: sets(&h.split_discs),
            duplicates: sets(&h.duplicates),
            no_art: list(&h.no_art),
            no_track_number: list(&numbered),
            tracks_without_number: h.no_track_number.iter().map(|(_, n)| n).sum(),
        })
    }

    /// What merging `albums` would do (HLT-2); null if nothing.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn merge_plan(&self, albums: Vec<i64>) -> Result<Option<Merge>, AppError> {
        Ok(self.db().merge(&albums)?.map(Merge::from))
    }

    /// Merges `albums` (HLT-2) by tag edits, as [`App::merge_plan`] says; written to the
    /// files too if that's on.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn merge_albums(&self, albums: Vec<i64>) -> Result<FileWrites, AppError> {
        let edits: Vec<(i64, &str, String)> = match self.db().merge(&albums)? {
            Some(health::Merge::AlbumArtist(name)) => albums
                .iter()
                .map(|&id| (id, "ALBUMARTIST", name.clone()))
                .collect(),
            Some(health::Merge::Discs(order)) => order
                .iter()
                .zip(1..)
                .map(|(&id, disc): (&i64, u32)| (id, "DISCNUMBER", disc.to_string()))
                .collect(),
            None => Vec::new(),
        };
        let mut writes = FileWrites::NONE;
        for (id, field, value) in edits {
            let w = self.edit_album(id, field, vec![value])?;
            writes.add(&w);
        }
        Ok(writes)
    }
}

impl FileWrites {
    /// Counts `other`'s failures in too.
    fn add(&mut self, other: &FileWrites) {
        self.failed += other.failed;
        if let Some(why) = other.reason {
            self.reason.get_or_insert(why);
        }
    }
}
