// SPDX-License-Identifier: MIT
//! Tag edits (MET-1, MET-2, MET-5), writing them to the files (MET-3, MET-4), and the
//! details view's tags (DET-2).

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::sync::{Arc, PoisonError};

use groovist_core::edit::{self, Edited};
use groovist_core::write::{self, WriteError};

use crate::player::Player;
use crate::{App, AppError, FileOpener, ScanEntry, now_secs};

/// The setting that writes edits to the files too (MET-3): on if `1`.
const WRITE_FILES_KEY: &str = "write_files";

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
    pub(crate) const NONE: Self = Self {
        failed: 0,
        reason: None,
    };

    /// None of `n` files written: the player didn't let go of its files.
    fn none_of(n: usize) -> Self {
        Self {
            failed: u32::try_from(n).unwrap_or(u32::MAX),
            reason: Some(WriteFailure::Other),
        }
    }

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
    pub(crate) fn change_album(
        &self,
        id: i64,
        change: impl FnOnce(&[i64]) -> Result<FileWrites, AppError>,
    ) -> Result<FileWrites, AppError> {
        self.change_albums(&[id], change)
    }

    /// [`App::change_album`] for several albums at once (a library-health merge): each one's
    /// playlist entries and queued blocks follow the album its tracks are in after.
    pub(crate) fn change_albums(
        &self,
        ids: &[i64],
        change: impl FnOnce(&[i64]) -> Result<FileWrites, AppError>,
    ) -> Result<FileWrites, AppError> {
        let mut befores = Vec::new();
        let mut tracks = Vec::new();
        {
            let db = self.db();
            for &id in ids {
                let these = db.album_track_ids(id)?;
                if let (Some(before), Some(&first)) = (db.album_identity(id)?, these.first()) {
                    befores.push((before, first));
                }
                tracks.extend(these);
            }
        }
        let writes = change(&tracks)?;
        {
            let mut db = self.db();
            db.regroup()?;
            if db.expire_written(now_secs() - edit::WRITTEN_KEPT_SECS)? > 0 {
                db.regroup()?;
            }
            for (before, track) in &befores {
                if let Some(now) = db.album_of_track(*track)? {
                    db.follow_album(now, before)?;
                }
            }
            self.art.prune(&db)?;
        }
        self.with_player(0, Player::library_changed);
        Ok(writes)
    }

    /// Writes `edited` to its tracks' files, if that setting is on (MET-3).
    pub(crate) fn write_edit(&self, edited: &Edited) -> Result<FileWrites, AppError> {
        let mut writes = FileWrites::NONE;
        if edited.tracks.is_empty() || !self.write_files()? {
            return Ok(writes);
        }
        let fields = [(edited.field.clone(), edited.values.clone())];
        let Some(_updating) = self.updating() else {
            edited
                .tracks
                .iter()
                .for_each(|_| writes.fail(WriteFailure::Other));
            return Ok(writes);
        };
        for &track in &edited.tracks {
            let done = |_: &[String]| self.db().written(track, edited, now_secs());
            if let Err(why) = self.write_track(track, &fields, false, false, done) {
                writes.fail(why);
            }
        }
        Ok(writes)
    }

    /// Writes a whole set of edits made together (`update album info`) to the files, if that
    /// setting is on (MET-3): each file of `edited`'s tracks once, with every field `all`
    /// sets on it, so a file whose values came from its path gets all the tags that say
    /// what it is. `edited` is what [`groovist_core::db::Db::edit_all`] made of `all`.
    pub(crate) fn write_together(
        &self,
        all: &[(Vec<i64>, String, Vec<String>)],
        edited: &[Edited],
    ) -> Result<FileWrites, AppError> {
        let mut writes = FileWrites::NONE;
        let mut tracks: Vec<i64> = edited
            .iter()
            .flat_map(|e| e.tracks.iter().copied())
            .collect();
        tracks.sort_unstable();
        tracks.dedup();
        if tracks.is_empty() || !self.write_files()? {
            return Ok(writes);
        }
        let Some(_updating) = self.updating() else {
            return Ok(FileWrites::none_of(tracks.len()));
        };
        for track in tracks {
            let fields: Vec<(String, Vec<String>)> = all
                .iter()
                .filter(|(ids, _, _)| ids.contains(&track))
                .map(|(_, field, values)| (field.clone(), values.clone()))
                .collect();
            let done = |unheld: &[String]| {
                let mut db = self.db();
                for e in edited
                    .iter()
                    .filter(|e| e.tracks.contains(&track) && !unheld.contains(&e.field))
                {
                    db.written(track, e, now_secs())?;
                }
                Ok(())
            };
            if let Err(why) = self.write_track(track, &fields, false, true, done) {
                writes.fail(why);
            }
        }
        Ok(writes)
    }

    /// Writes the old values back into the files of `tracks`' written edits of `field`
    /// (every field if `None`), and drops each edit whose file took them (MET-5).
    fn revert_files(&self, tracks: &[i64], field: Option<&str>) -> Result<FileWrites, AppError> {
        let mut writes = FileWrites::NONE;
        let edits = self.db().written_edits(tracks, field)?;
        if edits.is_empty() {
            return Ok(writes);
        }
        let Some(_updating) = self.updating() else {
            return Ok(FileWrites::none_of(edits.len()));
        };
        for e in edits {
            let fields = [(e.original.field.clone(), e.original.values.clone())];
            let done = |_: &[String]| self.db().unwritten(e.track, &e.original);
            if let Err(why) = self.write_track(e.track, &fields, true, false, done) {
                writes.fail(why);
            }
        }
        Ok(writes)
    }

    /// Files are written only with nothing reading them: the player holds (paused, every
    /// file closed) and waveforms wait, until the guard goes. `None` if the player didn't
    /// answer: nothing is written.
    fn updating(&self) -> Option<Updating<'_>> {
        let held = self.with_player(true, Player::hold);
        let updating = Updating {
            app: self,
            files: Some(self.files.write().unwrap_or_else(PoisonError::into_inner)),
        };
        held.then_some(updating)
    }

    /// Writes `fields` into track `track`'s file through Kotlin's opener, stores the file as
    /// it now reads, as a scan would, and once the provider has it, calls `done`. A
    /// `revert` puts back what the file had, whatever its values say now. Run under
    /// [`App::updating`].
    fn write_track(
        &self,
        track: i64,
        fields: &write::Fields,
        revert: bool,
        whole: bool,
        done: impl FnOnce(&[String]) -> Result<(), groovist_core::db::DbError>,
    ) -> Result<(), WriteFailure> {
        let opener: Arc<dyn FileOpener> = self
            .opener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(WriteFailure::Access)?;
        // A cover edit names its image: the file gets the image itself (none: taken away).
        let (covers, fields): (Vec<_>, Vec<_>) =
            fields.iter().cloned().partition(|(f, _)| f == write::COVER);
        let image = match covers.first().and_then(|(_, v)| v.first()) {
            Some(name) => Some(
                self.db()
                    .cover_image(name)
                    .map_err(|_| WriteFailure::Other)?,
            ),
            None => None,
        };
        // Reverting to a cover that isn't kept (none, or a picture that wasn't the front
        // one, which shows again): the written one is taken away.
        let cover = if covers.is_empty() {
            None
        } else {
            Some(image.flatten())
        };
        if !revert && covers.first().is_some_and(|(_, v)| !v.is_empty()) && cover == Some(None) {
            return Err(WriteFailure::Other);
        }
        let ((folder, doc_id), rel_path) = {
            let db = self.db();
            // Its values came from its path: written alone, a field would leave the file
            // with tags that say what it is, and the path's other values would go.
            if !revert && !whole && db.from_path(track).map_err(|_| WriteFailure::Other)? {
                return Err(WriteFailure::Untagged);
            }
            let document = db.track_document(track).map_err(|_| WriteFailure::Other)?;
            let rel_path = db.track_rel_path(track).map_err(|_| WriteFailure::Other)?;
            document.zip(rel_path).ok_or(WriteFailure::Access)?
        };
        let spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        // A copy an earlier write left must go back first: this write would replace it.
        recover(&spare, &*opener).map_err(|()| WriteFailure::Damaged)?;
        let fd = opener.open_for_writing(folder.clone(), doc_id.clone());
        if fd < 0 {
            return Err(WriteFailure::Access);
        }
        // SAFETY: `FileOpener::open_for_writing` gives up a descriptor it opened, until
        // `finish_writing` takes it back: nothing else uses it meanwhile.
        let mut writing = Writing {
            file: Some(unsafe { File::from_raw_fd(fd) }),
            opener: &*opener,
        };
        let file = writing.file.as_mut().ok_or(WriteFailure::Other)?;
        let of = format!("{folder}\n{doc_id}");
        if cover.is_some() && !revert {
            // What a revert puts back (MET-5): the file's own front cover.
            let old = write::front_cover_typed(file).map_err(|_| WriteFailure::Other)?;
            self.db()
                .front_cover_before(
                    track,
                    old.as_ref()
                        .map(|(image, mime)| (image.as_slice(), mime.as_deref())),
                )
                .map_err(|_| WriteFailure::Other)?;
        }
        let cover = cover.as_ref().map(|c| {
            c.as_ref()
                .map(|(image, mime)| (image.as_slice(), mime.as_deref()))
        });
        let mut unheld = Vec::new();
        let mut written = write::write(file, &fields, cover, &spare, &of);
        if whole && let Err(WriteError::NotHeld(fields_not_held)) = &written {
            // A whole set: the file gets what its tag can hold; the rest stay edits only.
            unheld.clone_from(fields_not_held);
            let held: Vec<(String, Vec<String>)> = fields
                .iter()
                .filter(|(f, _)| !unheld.contains(f))
                .cloned()
                .collect();
            written = write::write(file, &held, cover, &spare, &of);
        }
        written.map_err(|e| match e {
            WriteError::Unsupported | WriteError::Field(_) | WriteError::NotHeld(_) => {
                WriteFailure::Unsupported
            }
            WriteError::Check => WriteFailure::Check,
            WriteError::Restore(_) => WriteFailure::Damaged,
            _ => WriteFailure::Other,
        })?;
        drop(spare);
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
        // The provider may only save the file once it's closed.
        if !writing.finish() {
            return Err(WriteFailure::Other);
        }
        done(&unheld).map_err(|_| WriteFailure::Other)
    }
}

/// Puts back a file an earlier write left broken: the app died during it, or the file
/// couldn't be put back then (MET-4). `spare` is held. Err if a copy is still waiting.
pub(crate) fn recover(spare: &std::path::Path, opener: &dyn FileOpener) -> Result<(), ()> {
    let mut handed = None;
    let result = write::recover(spare, |of| {
        let Some((folder, doc_id)) = of.split_once('\n') else {
            return write::Reopened::Gone;
        };
        match opener.open_for_writing(folder.to_owned(), doc_id.to_owned()) {
            GONE => write::Reopened::Gone,
            fd if fd < 0 => write::Reopened::Unavailable,
            fd => {
                // SAFETY: a descriptor `open_for_writing` gave up, handed back below.
                let file = unsafe { File::from_raw_fd(fd) };
                // The copy goes to `recover` to close; the descriptor goes back to Kotlin.
                let copy = file.try_clone();
                handed = Some(file);
                copy.map_or(write::Reopened::Unavailable, write::Reopened::File)
            }
        }
    });
    if let Some(f) = handed {
        opener.finish_writing(f.into_raw_fd());
    }
    result.map_err(drop)
}

/// What [`FileOpener::open_for_writing`] gives for a document that's gone.
const GONE: i32 = -2;

/// [`App::updating`]'s guard.
struct Updating<'a> {
    app: &'a App,
    files: Option<std::sync::RwLockWriteGuard<'a, ()>>,
}

impl Drop for Updating<'_> {
    fn drop(&mut self) {
        self.files.take();
        self.app.with_player(0, Player::unhold);
    }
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
