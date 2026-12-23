// SPDX-License-Identifier: MIT
//! Tag edits (MET-1, MET-2, MET-5) and the details view's tags (DET-2).

use groovist_core::edit;

use groovist_core::db::{Db, DbError};

use crate::player::Player;
use crate::{App, AppError, now_secs};

/// Which group of the details view a field belongs to (DET-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TagGroup {
    Tags,
    MusicBrainz,
    ReplayGain,
}

impl From<edit::TagGroup> for TagGroup {
    fn from(g: edit::TagGroup) -> Self {
        match g {
            edit::TagGroup::Tags => Self::Tags,
            edit::TagGroup::MusicBrainz => Self::MusicBrainz,
            edit::TagGroup::ReplayGain => Self::ReplayGain,
        }
    }
}

/// Where a track's value comes from (DET-2).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TagSource {
    File,
    /// Worked out from the path: the file has no tags saying what it is (LIB-16).
    Path,
    /// A library edit, with the file's own values (empty: none).
    Library {
        file: Vec<String>,
    },
}

/// One field of a track.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrackTag {
    /// The Vorbis comment name, upper case: `ALBUMARTIST`.
    pub field: String,
    pub group: TagGroup,
    /// Empty if the track has none.
    pub values: Vec<String>,
    pub source: TagSource,
}

/// One field across an album's tracks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumTag {
    pub field: String,
    pub group: TagGroup,
    /// What every track has (empty: none has it); null if they differ.
    pub values: Option<Vec<String>>,
    /// How many different values the tracks have, none counting as one.
    pub distinct: u32,
    /// How many tracks have a library edit of it.
    pub edited: u32,
}

#[uniffi::export]
impl App {
    /// Every field of track `id` and where its value comes from (DET-2); null if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_tags(&self, id: i64) -> Result<Option<Vec<TrackTag>>, AppError> {
        Ok(self.db().track_tags(id)?.map(|tags| {
            tags.into_iter()
                .map(|t| TrackTag {
                    field: t.field,
                    group: t.group.into(),
                    values: t.values,
                    source: match t.source {
                        edit::TagSource::File => TagSource::File,
                        edit::TagSource::Path => TagSource::Path,
                        edit::TagSource::Library { file } => TagSource::Library { file },
                    },
                })
                .collect()
        }))
    }

    /// Every field across album `id`'s tracks (MET-1); null if it's gone.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_tags(&self, id: i64) -> Result<Option<Vec<AlbumTag>>, AppError> {
        Ok(self.db().album_tags(id)?.map(|tags| {
            tags.into_iter()
                .map(|t| AlbumTag {
                    field: t.field,
                    group: t.group.into(),
                    values: t.values,
                    distinct: t.distinct,
                    edited: t.edited,
                })
                .collect()
        }))
    }

    /// Sets `field` to `values` on track `id` as a library edit (MET-1, MET-2); no values
    /// removes it. Then regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn edit_track(&self, id: i64, field: &str, values: Vec<String>) -> Result<(), AppError> {
        self.db().edit(&[id], field, &values, now_secs())?;
        self.regroup()
    }

    /// Sets `field` to `values` on every track of album `id` (MET-1). Then regroups (the
    /// album keeps its id), and playlists and the queue follow its new identity (PLS-2).
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn edit_album(&self, id: i64, field: &str, values: Vec<String>) -> Result<(), AppError> {
        self.change_album(id, |db, tracks| db.edit(tracks, field, &values, now_secs()))
    }

    /// Drops track `id`'s edit of `field` (every edit if null), so the file's value shows
    /// again (MET-5). Then regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn revert_track(&self, id: i64, field: Option<String>) -> Result<(), AppError> {
        self.db().revert(&[id], field.as_deref())?;
        self.regroup()
    }

    /// Drops the edits of `field` (every edit if null) on every track of album `id`. Then
    /// regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn revert_album(&self, id: i64, field: Option<String>) -> Result<(), AppError> {
        self.change_album(id, |db, tracks| db.revert(tracks, field.as_deref()))
    }
}

impl App {
    /// Runs `change` on album `id`'s tracks, regroups, and moves the playlist entries and
    /// queued blocks that stored the album along with its new identity, before the player
    /// reloads the queue.
    fn change_album(
        &self,
        id: i64,
        change: impl FnOnce(&mut Db, &[i64]) -> Result<(), DbError>,
    ) -> Result<(), AppError> {
        {
            let mut db = self.db();
            let before = db.album_identity(id)?;
            let tracks = db.album_track_ids(id)?;
            change(&mut db, &tracks)?;
            db.regroup()?;
            if let Some(before) = before {
                db.follow_album(id, &before)?;
            }
            self.art.prune(&db)?;
        }
        self.with_player(0, Player::library_changed);
        Ok(())
    }
}
