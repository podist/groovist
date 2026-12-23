// SPDX-License-Identifier: MIT
//! Tag edits (MET-1, MET-2, MET-5), writing them to the files (MET-3, MET-4), and the
//! details view's tags (DET-2).

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use groovist_core::edit::{self, Edited};
use groovist_core::write::{self, WriteError};

use crate::player::{PlaybackState, Player};
use crate::{App, AppError, FileOpener, ScanEntry, now_secs};

/// The setting that writes edits to the files too (MET-3): on if `1`.
const WRITE_FILES_KEY: &str = "write_files";

/// Puts back a file a write left broken, the app having died during it (MET-4). Done before
/// the next write, which would replace the copy; `spare` is held.
pub(crate) fn recover(spare: &std::path::Path, opener: &dyn FileOpener) {
    let reopen = |of: &str| {
        let (folder, doc_id) = of.split_once('\n')?;
        let fd = opener.open_for_writing(folder.to_owned(), doc_id.to_owned());
        // SAFETY: a descriptor `open_for_writing` gave up, handed back below.
        (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })
    };
    let mut handed = None;
    // The copy goes to `recover` to close; the descriptor itself goes back to Kotlin.
    let _ = write::recover(spare, |of| {
        let file = reopen(of)?;
        let copy = file.try_clone().ok();
        handed = Some(file);
        copy
    });
    if let Some(f) = handed {
        opener.finish_writing(f.into_raw_fd());
    }
}

/// Which tracks the player opened last and which one is being written, so neither uses a
/// file while the other changes it. The player's published state lags; this doesn't.
#[derive(Default)]
pub(crate) struct FileUse {
    state: Mutex<UseState>,
    written: Condvar,
}

#[derive(Default)]
struct UseState {
    /// The last two the player opened: the playing track and the next.
    opened: [Option<i64>; 2],
    writing: Option<i64>,
}

impl FileUse {
    fn lock(&self) -> std::sync::MutexGuard<'_, UseState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before the player opens track `id`: waits out a write to it, and notes it as open.
    pub(crate) fn opening(&self, id: i64) {
        let mut s = self.lock();
        while s.writing == Some(id) {
            s = self.written.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        if s.opened[1] != Some(id) {
            s.opened = [s.opened[1], Some(id)];
        }
    }

    /// Starts writing track `id`, unless the player has it open: `open` by its state, or by
    /// what it last opened while `playing`. Done when the guard goes.
    fn start(&self, id: i64, playing: bool, open: &[i64]) -> Option<WritingUse<'_>> {
        let mut s = self.lock();
        if open.contains(&id) || (playing && s.opened.contains(&Some(id))) {
            return None;
        }
        s.writing = Some(id);
        Some(WritingUse(self))
    }
}

#[cfg(test)]
impl FileUse {
    pub(crate) fn start_for_test(&self, id: i64, playing: bool) -> Option<impl Drop + '_> {
        self.start(id, playing, &[])
    }
}

/// A write under way, in [`FileUse`].
struct WritingUse<'a>(&'a FileUse);

impl Drop for WritingUse<'_> {
    fn drop(&mut self) {
        self.0.lock().writing = None;
        self.0.written.notify_all();
    }
}

/// Why a file wasn't written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WriteFailure {
    /// It couldn't be opened for writing: no write access to its folder, or it's gone.
    Access,
    /// Its format, or the field, can't be written.
    Unsupported,
    /// It didn't read back as written, so it was put back as it was (MET-4).
    Check,
    /// Its values come from its path: it has no tags of its own yet.
    Untagged,
    /// The player has it open, playing or next.
    Playing,
    /// A write failed and the file couldn't be put back: it may be damaged.
    Damaged,
    /// Reading or writing it failed.
    Other,
}

/// How writing an edit to the files went.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileWrites {
    /// How many files weren't written; their edits stay in the library.
    pub failed: u32,
    /// Why the first of them wasn't.
    pub reason: Option<WriteFailure>,
}

impl FileWrites {
    const NONE: Self = Self {
        failed: 0,
        reason: None,
    };

    fn fail(&mut self, why: WriteFailure) {
        self.failed += 1;
        self.reason.get_or_insert(why);
    }
}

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
    /// A library edit, with the file's own values (empty: none); once `written` to the
    /// file, what it had before, which a revert puts back.
    Library {
        file: Vec<String>,
        written: bool,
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
                        edit::TagSource::Library { file, written } => {
                            TagSource::Library { file, written }
                        }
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

    /// Whether edits are written to the files too (MET-3); off by default.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn write_files(&self) -> Result<bool, AppError> {
        Ok(self.db().setting(WRITE_FILES_KEY)?.as_deref() == Some("1"))
    }

    /// Turns writing edits to the files on or off. Kotlin first gets write access to the
    /// folders.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_write_files(&self, on: bool) -> Result<(), AppError> {
        self.db()
            .set_setting(WRITE_FILES_KEY, if on { "1" } else { "0" })?;
        Ok(())
    }

    /// Sets `field` to `values` on track `id` as a library edit (MET-1, MET-2), and in its
    /// file if that setting is on (MET-3); no values removes it. Then regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn edit_track(
        &self,
        id: i64,
        field: &str,
        values: Vec<String>,
    ) -> Result<FileWrites, AppError> {
        let edited = self.db().edit(&[id], field, &values, now_secs())?;
        let writes = self.write_edit(&edited)?;
        self.regroup()?;
        Ok(writes)
    }

    /// Sets `field` to `values` on every track of album `id` (MET-1), in the files too if
    /// that setting is on. Then regroups (the album keeps its id), and playlists and the
    /// queue follow its new identity (PLS-2).
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn edit_album(
        &self,
        id: i64,
        field: &str,
        values: Vec<String>,
    ) -> Result<FileWrites, AppError> {
        self.change_album(id, |tracks| {
            let edited = self.db().edit(tracks, field, &values, now_secs())?;
            self.write_edit(&edited)
        })
    }

    /// Drops track `id`'s edit of `field` (every edit if null), so the file's value shows
    /// again (MET-5); a written edit's file gets its old value back first, whatever the
    /// setting. Then regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn revert_track(&self, id: i64, field: Option<String>) -> Result<FileWrites, AppError> {
        let writes = self.revert_files(&[id], field.as_deref())?;
        self.db().revert(&[id], field.as_deref())?;
        self.regroup()?;
        Ok(writes)
    }

    /// Drops the edits of `field` (every edit if null) on every track of album `id`, as
    /// [`App::revert_track`]. Then regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands arguments over owned"
    )]
    pub fn revert_album(&self, id: i64, field: Option<String>) -> Result<FileWrites, AppError> {
        self.change_album(id, |tracks| {
            let writes = self.revert_files(tracks, field.as_deref())?;
            self.db().revert(tracks, field.as_deref())?;
            Ok(writes)
        })
    }
}

impl App {
    /// Runs `change` on album `id`'s tracks, regroups, and moves the playlist entries and
    /// queued blocks that stored the album along with its new identity, before the player
    /// reloads the queue. The database isn't held while `change` writes files.
    fn change_album(
        &self,
        id: i64,
        change: impl FnOnce(&[i64]) -> Result<FileWrites, AppError>,
    ) -> Result<FileWrites, AppError> {
        let (before, tracks) = {
            let db = self.db();
            (db.album_identity(id)?, db.album_track_ids(id)?)
        };
        let writes = change(&tracks)?;
        {
            let mut db = self.db();
            db.regroup()?;
            if db.expire_written(now_secs() - edit::WRITTEN_KEPT_SECS)? > 0 {
                db.regroup()?;
            }
            if let Some(before) = before {
                db.follow_album(id, &before)?;
            }
            self.art.prune(&db)?;
        }
        self.with_player(0, Player::library_changed);
        Ok(writes)
    }

    /// Writes `edited` to its tracks' files, if that setting is on (MET-3).
    fn write_edit(&self, edited: &Edited) -> Result<FileWrites, AppError> {
        let mut writes = FileWrites::NONE;
        if edited.tracks.is_empty() || !self.write_files()? {
            return Ok(writes);
        }
        let fields = [(edited.field.clone(), edited.values.clone())];
        for &track in &edited.tracks {
            match self.write_track(track, &fields, None) {
                Ok(()) => self.db().written(track, edited, now_secs())?,
                Err(Unwritten::Failed(why)) => writes.fail(why),
                // Only a revert expects anything.
                Err(Unwritten::Changed) => writes.fail(WriteFailure::Other),
            }
        }
        Ok(writes)
    }

    /// Writes the old values back into the files of `tracks`' written edits of `field`
    /// (every field if `None`), and drops each edit whose file took them (MET-5). A file
    /// changed elsewhere since keeps its values, and its edit goes: the file is the truth.
    fn revert_files(&self, tracks: &[i64], field: Option<&str>) -> Result<FileWrites, AppError> {
        let mut writes = FileWrites::NONE;
        let edits = self.db().written_edits(tracks, field)?;
        for e in edits {
            let fields = [(e.original.field.clone(), e.original.values.clone())];
            let expect = [(e.original.field.clone(), e.value.clone())];
            match self.write_track(e.track, &fields, Some(&expect)) {
                Ok(()) | Err(Unwritten::Changed) => self.db().unwritten(e.track, &e.original)?,
                Err(Unwritten::Failed(why)) => writes.fail(why),
            }
        }
        Ok(writes)
    }

    /// The tracks the player has open: the current one and the next, ready for a gapless
    /// change. Writing could move the audio under their decoders.
    fn open_tracks(&self) -> Vec<i64> {
        self.player_state()
            .filter(|s| !matches!(s.state, PlaybackState::Idle | PlaybackState::Ended))
            .and_then(|s| {
                let at = usize::try_from(s.index?).ok()?;
                Some(
                    s.queue
                        .iter()
                        .skip(at)
                        .take(2)
                        .map(|q| q.track.id)
                        .collect(),
                )
            })
            .unwrap_or_default()
    }

    /// Writes `fields` into track `track`'s file through Kotlin's opener, if it holds
    /// `expect`; then stores the file as it now reads, as a scan would.
    fn write_track(
        &self,
        track: i64,
        fields: &write::Fields,
        expect: Option<&write::Fields>,
    ) -> Result<(), Unwritten> {
        let failed = |why| Unwritten::Failed(why);
        let opener: Arc<dyn FileOpener> = self
            .opener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(failed(WriteFailure::Access))?;
        let ((folder, doc_id), rel_path) = {
            let db = self.db();
            // Its values came from its path: written alone, a field would leave the file
            // with tags that say what it is, and the path's other values would go.
            if db
                .from_path(track)
                .map_err(|_| failed(WriteFailure::Other))?
            {
                return Err(failed(WriteFailure::Untagged));
            }
            let document = db
                .track_document(track)
                .map_err(|_| failed(WriteFailure::Other))?;
            let rel_path = db
                .track_rel_path(track)
                .map_err(|_| failed(WriteFailure::Other))?;
            document.zip(rel_path).ok_or(failed(WriteFailure::Access))?
        };
        let spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        recover(&spare, &*opener);
        let open = self.open_tracks();
        let Some(_use) = self.file_use.start(track, !open.is_empty(), &open) else {
            return Err(failed(WriteFailure::Playing));
        };
        let fd = opener.open_for_writing(folder.clone(), doc_id.clone());
        if fd < 0 {
            return Err(failed(WriteFailure::Access));
        }
        // SAFETY: `FileOpener::open_for_writing` gives up a descriptor it opened, until
        // `finish_writing` takes it back: nothing else uses it meanwhile.
        let mut writing = Writing {
            file: Some(unsafe { File::from_raw_fd(fd) }),
            opener: &*opener,
        };
        let file = writing.file.as_mut().ok_or(failed(WriteFailure::Other))?;
        {
            let of = format!("{folder}\n{doc_id}");
            write::write(file, fields, expect, &spare, &of).map_err(|e| match e {
                WriteError::Changed => Unwritten::Changed,
                WriteError::Unsupported | WriteError::Field(_) => failed(WriteFailure::Unsupported),
                WriteError::Check => failed(WriteFailure::Check),
                WriteError::Restore(_) => failed(WriteFailure::Damaged),
                _ => failed(WriteFailure::Other),
            })?;
        }
        // Written: if storing it fails, the next scan reads it again (it changed).
        if let (Ok(meta), Ok(_)) = (file.metadata(), file.seek(SeekFrom::Start(0))) {
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            let entry = ScanEntry {
                rel_path,
                doc_id,
                size: meta.len(),
                mtime_ms,
            };
            self.scan_file(&folder, entry, file.as_raw_fd()).ok();
        }
        // The provider may only commit the file once it's closed.
        if writing.finish() {
            Ok(())
        } else {
            Err(failed(WriteFailure::Other))
        }
    }
}

/// Why a file wasn't written.
enum Unwritten {
    Failed(WriteFailure),
    /// It doesn't hold what a revert expected: it changed elsewhere.
    Changed,
}

/// A file open for writing, handed back to Kotlin to close: closing tells the document
/// provider the write is done, which it may need to save it or announce it.
struct Writing<'a> {
    file: Option<File>,
    opener: &'a dyn FileOpener,
}

impl Writing<'_> {
    /// Hands the file back; false if the provider failed to save it.
    fn finish(mut self) -> bool {
        self.file
            .take()
            .is_some_and(|f| self.opener.finish_writing(f.into_raw_fd()))
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            self.opener.finish_writing(f.into_raw_fd());
        }
    }
}
