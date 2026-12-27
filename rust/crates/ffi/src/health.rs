// SPDX-License-Identifier: MIT
//! Library health (HLT-1) and its merge fix (HLT-2).

use std::collections::HashMap;

use groovist_core::health;
use groovist_core::library::AlbumSort as CoreSort;

use crate::edit::FileWrites;
use crate::{AlbumTile, App, AppError, now_secs};

/// The library's health: the albums each issue affects.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LibraryHealth {
    pub no_year: Vec<AlbumTile>,
    /// Each set should be one album: it merges under one album artist.
    pub artist_splits: Vec<SplitAlbums>,
    /// Each set is one album's parts, in order: it merges by numbering their discs.
    pub split_discs: Vec<SplitAlbums>,
    pub duplicates: Vec<Vec<AlbumTile>>,
    pub no_art: Vec<AlbumTile>,
    pub no_track_number: Vec<AlbumTile>,
    /// How many tracks [`Self::no_track_number`]'s albums have with no number.
    pub tracks_without_number: u32,
}

/// Albums that should be one, and what merging them does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SplitAlbums {
    pub albums: Vec<AlbumTile>,
    pub merge: Merge,
}

/// What a merge would do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Merge {
    /// Every track gets this album artist.
    AlbumArtist { name: String },
    /// The albums' discs are numbered on from one another: this many in all.
    Discs { count: u32 },
}

impl From<health::Merge> for Merge {
    fn from(m: health::Merge) -> Self {
        match m {
            health::Merge::AlbumArtist(name) => Self::AlbumArtist { name },
            health::Merge::Discs(count) => Self::Discs { count },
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
        let splits = |splits: Vec<health::Split>| {
            splits
                .into_iter()
                .map(|s| SplitAlbums {
                    albums: list(&s.albums),
                    merge: s.plan.merge.into(),
                })
                .filter(|s| s.albums.len() > 1)
                .collect()
        };
        let numbered: Vec<i64> = h.no_track_number.iter().map(|(id, _)| *id).collect();
        Ok(LibraryHealth {
            no_year: list(&h.no_year),
            artist_splits: splits(h.artist_splits),
            split_discs: splits(h.split_discs),
            duplicates: sets(&h.duplicates),
            no_art: list(&h.no_art),
            no_track_number: list(&numbered),
            tracks_without_number: h.no_track_number.iter().map(|(_, n)| n).sum(),
        })
    }

    /// Merges `albums` (HLT-2) by tag edits, if merging them still does what `shown` says;
    /// written to the files too if that's on. Null if it no longer does (the library
    /// changed): nothing is changed.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn merge_albums(
        &self,
        albums: Vec<i64>,
        shown: Merge,
    ) -> Result<Option<FileWrites>, AppError> {
        let Some(plan) = self.db().merge_plan(&albums)? else {
            return Ok(None);
        };
        if Merge::from(plan.merge.clone()) != shown {
            return Ok(None);
        }
        let writes = self.change_albums(&albums, |_| {
            // All the edits or none: a merge isn't left half made.
            let edits = self.db().edit_all(&plan.edits, now_secs())?;
            let mut writes = FileWrites::NONE;
            for edited in &edits {
                writes.add(&self.write_edit(edited)?);
            }
            Ok(writes)
        })?;
        Ok(Some(writes))
    }
}

impl FileWrites {
    /// Counts `other`'s failures in too.
    pub(crate) fn add(&mut self, other: &FileWrites) {
        self.failed += other.failed;
        if let Some(why) = other.reason {
            self.reason.get_or_insert(why);
        }
    }
}
