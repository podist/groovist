// SPDX-License-Identifier: MIT
//! The UniFFI surface Kotlin calls (the only bridge to Rust). Thin: each function hands
//! straight to `groovist-core`.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::{BorrowedFd, FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use groovist_core::art::{self, Art, ArtError};
use groovist_core::db::{Db, DbError};
use groovist_core::folders::Folder;
use groovist_core::group;
use groovist_core::library;
use groovist_core::playlist;
use groovist_core::queue::{Block, BlockKind, NewBlock, Part, Queue, View};
use groovist_core::queue_store::QueuedTrack;
use groovist_core::restore;
use groovist_core::scan;
use groovist_core::waveform::Levels;

mod artist_info;
mod details;
mod edit;
mod fix;
mod fix_all;
mod gain;
mod health;
mod lyrics;
mod net;
mod player;

pub use details::{
    AlbumFormats, AndroidRate, AudioFormat, DeviceKind, FormatTrack, OutputDevice, SignalPath,
    TrackDetails,
};
use gain::{Gained, Level};
pub use gain::{ReplayGain, ReplayGainMode};
pub use player::{
    OutputChange, PlaybackState, PlayerEvents, PlayerState, QueueItem, QueueTrack, StreamInfo,
};
use player::{Player, Shuffle, Source, Store};
use tonearm::decode::{DecodeOptions, Decoder, SymphoniaDecoder};
use tonearm::sink::Sink;

uniffi::setup_scaffolding!();

/// Opens a library file for the player (only Kotlin can: the folder grants are its).
#[uniffi::export(with_foreign)]
pub trait FileOpener: Send + Sync {
    /// Opens document `doc_id` of picked folder `folder` (its key) for reading, and gives up
    /// the descriptor: Rust closes it. -1 if it can't be opened.
    fn open(&self, folder: String, doc_id: String) -> i32;
    /// As [`FileOpener::open`], for reading and writing (MET-3). -1 if it can't be: no
    /// write access to the folder, among others. Rust doesn't close the descriptor: it
    /// hands it back through [`FileOpener::finish_writing`].
    fn open_for_writing(&self, folder: String, doc_id: String) -> i32;
    /// Closes a descriptor from [`FileOpener::open_for_writing`], so the provider knows the
    /// write is done; false if it failed to save it.
    fn finish_writing(&self, fd: i32) -> bool;
}

/// The app's version.
#[uniffi::export]
#[must_use]
pub fn version() -> String {
    groovist_core::version().to_owned()
}

/// Where the app keeps its files.
#[derive(uniffi::Record)]
pub struct AppConfig {
    /// For `userdata.db`: the backed-up files directory.
    pub userdata_dir: String,
    /// For `library.db`: the no-backup files directory.
    pub library_dir: String,
}

/// A failure Kotlin sees as `AppException`, with the message to show.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum AppError {
    #[error(transparent)]
    Db(DbError),
    /// A file to import that isn't a groovist export (BAK-6).
    #[error("not a groovist library export")]
    NotAnExport,
    /// A database (a restored backup, an export) written by a newer groovist.
    #[error("written by a newer groovist")]
    TooNew,
    #[error("file: {0}")]
    Io(#[from] std::io::Error),
    #[error("reading a file: {0}")]
    Read(String),
}

impl From<DbError> for AppError {
    fn from(e: DbError) -> Self {
        match e {
            DbError::NotAnExport => Self::NotAnExport,
            DbError::TooNew { .. } => Self::TooNew,
            e => Self::Db(e),
        }
    }
}

/// A music folder the user picked.
#[derive(uniffi::Record)]
pub struct MusicFolder {
    /// The folder's key: the provider's authority, `/`, the tree's document ID
    /// (`com.android.externalstorage.documents/primary:Music`).
    pub doc_id: String,
    /// The tree URI the folder picker returned.
    pub tree_uri: String,
}

/// One file in a picked folder's listing, as the document provider reported it.
#[derive(uniffi::Record)]
pub struct ScanEntry {
    /// The path below the picked folder, `/`-separated.
    pub rel_path: String,
    pub size: u64,
    /// Last modified, in ms since 1970.
    pub mtime_ms: i64,
    /// The provider's document ID, to open it by.
    pub doc_id: String,
}

/// An image an album without a cover would use, not read yet.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct WantedImage {
    /// The picked folder's key.
    pub folder: String,
    /// The path below it.
    pub rel_path: String,
}

/// How the album grid is sorted (BRW-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AlbumSort {
    Year,
    Title,
    Artist,
}

impl From<AlbumSort> for library::AlbumSort {
    fn from(s: AlbumSort) -> Self {
        match s {
            AlbumSort::Year => Self::Year,
            AlbumSort::Title => Self::Title,
            AlbumSort::Artist => Self::Artist,
        }
    }
}

/// A section header in the album grid (BRW-4); Kotlin words `Undated`, `Symbol` and
/// `Compilations`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AlbumHeader {
    Year {
        year: u32,
    },
    Undated,
    Letter {
        letter: String,
    },
    Symbol,
    /// `letter`: the letter its sort name files under, for the jump list; null for `#`.
    Artist {
        name: String,
        letter: Option<String>,
    },
    Compilations,
    UnknownArtist,
}

/// An album as a grid tile shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumTile {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    /// The cover's thumbnail file; null for the placeholder.
    pub cover_path: Option<String>,
    pub track_count: u32,
    pub duration_ms: u64,
}

/// One header and its albums.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumSection {
    pub header: AlbumHeader,
    pub albums: Vec<AlbumTile>,
}

/// One track on an album page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrackRow {
    pub id: i64,
    pub disc: u32,
    pub number: Option<u32>,
    pub title: String,
    /// Set only when it differs from the album's artist.
    pub artist: Option<String>,
    pub duration_ms: u64,
}

/// An album page (BRW-7, BRW-8).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumPage {
    pub id: i64,
    pub title: String,
    pub artist: String,
    /// The first album artist; null for a compilation.
    pub artist_id: Option<i64>,
    /// A compilation: its artist line reads “Various Artists”.
    pub compilation: bool,
    pub year: Option<u32>,
    /// This release's year, when it differs from [`Self::year`] (a reissue).
    pub release_year: Option<u32>,
    pub release_type: String,
    pub duration_ms: u64,
    pub cover_path: Option<String>,
    /// The codec, bit depth and sample rate every track shares; null where they differ.
    pub codec: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    /// Whether the tracks span more than one disc (disc headers show).
    pub multi_disc: bool,
    pub tracks: Vec<TrackRow>,
}

/// One row of the artists list (BRW-5).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistRow {
    pub id: i64,
    pub name: String,
    /// A letter header, or the `#` one ([`AlbumHeader::Letter`] or [`AlbumHeader::Symbol`]).
    pub header: AlbumHeader,
    pub album_count: u32,
    /// Its `artist` image; null for the cover mosaic.
    pub image_path: Option<String>,
    /// Up to four covers, newest first, for the mosaic.
    pub cover_paths: Vec<String>,
}

/// A section of an artist page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseGroup {
    Albums,
    Eps,
    Singles,
    Live,
    Compilations,
    AppearsOn,
}

/// One release group on an artist page and its albums.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReleaseSection {
    pub group: ReleaseGroup,
    pub albums: Vec<AlbumTile>,
}

/// An artist page (BRW-6).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistPage {
    pub id: i64,
    pub name: String,
    pub sections: Vec<ReleaseSection>,
    /// `about`, offline: its own albums, their first and last years and total length.
    pub album_count: u32,
    pub first_year: Option<u32>,
    pub last_year: Option<u32>,
    pub duration_ms: u64,
}

/// A track found by search; it opens its album.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrackHit {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album_id: i64,
    pub album_title: String,
    pub cover_path: Option<String>,
}

/// What a search finds (BRW-11): albums, artists, then tracks, each best first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchResults {
    pub albums: Vec<AlbumTile>,
    pub artists: Vec<ArtistRow>,
    pub tracks: Vec<TrackHit>,
}

/// Something to add to a playlist (PLS-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PlaylistItem {
    Album { id: i64 },
    Track { id: i64 },
}

/// A playlist in the `playlists` list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistRow {
    pub id: i64,
    pub name: String,
    /// Its entries, missing ones included.
    pub items: u32,
    pub duration_ms: u64,
    /// Up to four different covers, for the mosaic.
    pub cover_paths: Vec<String>,
}

/// One entry of a playlist page: a whole album or a single track (PLS-2).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistEntry {
    pub id: i64,
    pub is_album: bool,
    /// The album to open (a track entry's album); null if missing.
    pub album_id: Option<i64>,
    pub track_id: Option<i64>,
    /// Not in the library (PLS-4): shown greyed with “file not found”.
    pub missing: bool,
    pub title: String,
    pub artist: String,
    /// A track entry's album.
    pub album: Option<String>,
    /// An album entry's year.
    pub year: Option<u32>,
    pub track_count: u32,
    pub duration_ms: u64,
    pub cover_path: Option<String>,
}

/// A playlist's page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistPage {
    pub id: i64,
    pub name: String,
    pub entries: Vec<PlaylistEntry>,
}

/// What matching the library to a restored backup found (BAK-5).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MatchReport {
    pub entries: u32,
    pub matched_entries: u32,
    pub edits: u32,
    pub matched_edits: u32,
    /// The playlist entries not found.
    pub missing: Vec<MissingEntry>,
}

/// A playlist entry a restore didn't find.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MissingEntry {
    pub playlist: String,
    pub is_album: bool,
    pub title: String,
    pub artist: String,
}

impl From<restore::MatchReport> for MatchReport {
    fn from(r: restore::MatchReport) -> Self {
        Self {
            entries: r.entries,
            matched_entries: r.matched_entries,
            edits: r.edits,
            matched_edits: r.matched_edits,
            missing: r
                .missing
                .into_iter()
                .map(|m| MissingEntry {
                    playlist: m.playlist,
                    is_album: m.is_album,
                    title: m.title,
                    artist: m.artist,
                })
                .collect(),
        }
    }
}

impl From<ScanEntry> for scan::Entry {
    fn from(e: ScanEntry) -> Self {
        Self {
            rel_path: e.rel_path,
            size: e.size,
            mtime_ms: e.mtime_ms,
        }
    }
}

/// Writes every later Rust panic to `dir` as a crash report (PRV-9). Call first thing, before
/// creating [`App`]. `dir` should be out of backups (the no-backup directory).
#[uniffi::export]
pub fn install_crash_capture(dir: String) {
    groovist_core::crash::install(PathBuf::from(dir));
}

/// Stores a JVM crash report (an uncaught exception's stack trace) in `dir`.
///
/// # Errors
/// If it can't be written.
#[uniffi::export]
pub fn record_jvm_crash(dir: String, body: &str) -> Result<(), AppError> {
    groovist_core::crash::record(&PathBuf::from(dir), groovist_core::crash::Kind::Jvm, body)?;
    Ok(())
}

/// How many crash reports `dir` holds.
///
/// # Errors
/// If the directory can't be read.
#[uniffi::export]
pub fn crash_report_count(dir: String) -> Result<u32, AppError> {
    let n = groovist_core::crash::count(&PathBuf::from(dir))?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Every crash report in one text, newest first, for the user to save to a file.
///
/// # Errors
/// If a report can't be read.
#[uniffi::export]
pub fn export_crash_reports(dir: String) -> Result<String, AppError> {
    Ok(groovist_core::crash::export(&PathBuf::from(dir))?)
}

/// Deletes every crash report in `dir`.
///
/// # Errors
/// If one can't be deleted.
#[uniffi::export]
pub fn clear_crash_reports(dir: String) -> Result<(), AppError> {
    Ok(groovist_core::crash::clear(&PathBuf::from(dir))?)
}

/// The app's Rust side: one per process, made by the Application.
#[derive(uniffi::Object)]
pub struct App {
    db: Arc<Mutex<Db>>,
    art: Arc<Art>,
    /// Made by [`App::start_player`] (the playback service): the app's other screens work
    /// without it.
    player: Mutex<Option<Player>>,
    /// The ReplayGain settings as playback applies them.
    level: Arc<Level>,
    /// Kotlin's file opener, given with the player.
    opener: Mutex<Option<Arc<dyn FileOpener>>>,
    /// Where a file is copied while it's written (MET-4), held while writing: one at a time.
    spare: Mutex<PathBuf>,
    /// Held for writing while files are written; for reading while a waveform decodes one.
    files: std::sync::RwLock<()>,
    /// The last tracks decoded for waveforms, with their loudness; newest last.
    waves: Mutex<Vec<(i64, Levels)>>,
    /// Counts [`App::waveform`] calls, so a newer one abandons an older one.
    wave_calls: AtomicU64,
    /// Online requests' fetcher and rate.
    net: net::Net,
    /// The `fix all` run.
    fix_all: fix_all::FixAll,
}

#[uniffi::export]
impl App {
    /// Opens the databases, creating and migrating them as needed.
    ///
    /// # Errors
    /// If a database can't be opened, or is newer than this build (a restored backup).
    #[uniffi::constructor]
    pub fn new(config: AppConfig) -> Result<Self, AppError> {
        let library = PathBuf::from(config.library_dir);
        let db = Db::open(&PathBuf::from(config.userdata_dir), &library)?;
        let art = Art::new(library.join("art")).map_err(|e| AppError::Read(e.to_string()))?;
        let replaygain = ReplayGain::from_settings(
            db.setting(gain::MODE_KEY)?.as_deref(),
            db.setting(gain::PREAMP_KEY)?.as_deref(),
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            art: Arc::new(art),
            player: Mutex::new(None),
            level: Arc::new(Level::new(replaygain)),
            opener: Mutex::new(None),
            spare: Mutex::new(library.join("write.spare")),
            files: std::sync::RwLock::new(()),
            waves: Mutex::new(Vec::new()),
            wave_calls: AtomicU64::new(0),
            net: net::Net::default(),
            fix_all: fix_all::FixAll::default(),
        })
    }

    /// A stored setting; null if never set.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn setting(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self.db().setting(key)?)
    }

    /// Stores a setting.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        Ok(self.db().set_setting(key, value)?)
    }

    /// The ReplayGain settings (PLY-6).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn replaygain(&self) -> Result<ReplayGain, AppError> {
        let db = self.db();
        Ok(ReplayGain::from_settings(
            db.setting(gain::MODE_KEY)?.as_deref(),
            db.setting(gain::PREAMP_KEY)?.as_deref(),
        ))
    }

    /// Stores the ReplayGain settings; playback follows them within its buffer (about 4 s).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_replaygain(&self, settings: ReplayGain) -> Result<(), AppError> {
        let settings = ReplayGain::from_settings(
            Some(groovist_core::replaygain::Mode::from(settings.mode).key()),
            Some(&settings.preamp_db.to_string()),
        );
        {
            let db = self.db();
            db.set_setting(
                gain::MODE_KEY,
                groovist_core::replaygain::Mode::from(settings.mode).key(),
            )?;
            db.set_setting(gain::PREAMP_KEY, &settings.preamp_db.to_string())?;
        }
        self.level.set(settings);
        Ok(())
    }

    /// Track `track`'s waveform in `bins` loudness levels, from 0 (silence) to 1 (its loudest
    /// stretch), for now playing (PLY-13); empty if it holds no audio. Decoded once a session (the last few
    /// are kept), which takes a while: call it off the main thread; any number of bins
    /// then comes from that one decode, for fine scrubbing's zoom (PLY-12). A later call that
    /// decodes abandons one still decoding.
    ///
    /// # Errors
    /// If the player isn't started, the track can't be opened or decoded, or a later call
    /// abandoned this one.
    pub fn waveform(&self, track: i64, bins: u32) -> Result<Vec<f32>, AppError> {
        let n = usize::try_from(bins).unwrap_or(usize::MAX);
        {
            let waves = self.waves.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, levels)) = waves.iter().find(|(t, _)| *t == track) {
                return Ok(levels.bins(n));
            }
        }
        let call = self.wave_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let opener = self
            .opener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| AppError::Read("the player isn't started".into()))?;
        // Not while files are written.
        let _files = self.files.read().unwrap_or_else(PoisonError::into_inner);
        let mut decoder = open_decoder(&self.db, opener.as_ref(), track).map_err(AppError::Read)?;
        let mut levels = Levels::new(decoder.format().sample_rate);
        let mut chunk = Vec::new();
        while decoder
            .next_chunk(&mut chunk)
            .map_err(|e| AppError::Read(e.to_string()))?
        {
            if self.wave_calls.load(Ordering::SeqCst) != call {
                return Err(AppError::Read("a later waveform took over".into()));
            }
            levels.push(&chunk, usize::from(decoder.format().channels));
        }
        levels.finish();
        let w = levels.bins(n);
        let mut waves = self.waves.lock().unwrap_or_else(PoisonError::into_inner);
        waves.push((track, levels));
        if waves.len() > KEPT_WAVES {
            waves.remove(0);
        }
        Ok(w)
    }

    /// The accent of the cover thumbnail at `cover_path` (BRW-13): its most prominent vivid
    /// colour as `0xRRGGBB`, brightened to read on black; null if it has none.
    ///
    /// # Errors
    /// If the image can't be read.
    pub fn cover_accent(&self, cover_path: String) -> Result<Option<u32>, AppError> {
        let rgb = groovist_core::accent::of_image(&PathBuf::from(cover_path))
            .map_err(|e| AppError::Read(e.to_string()))?;
        Ok(rgb.map(|[r, g, b]| u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)))
    }

    /// Every playlist, by name.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlists(&self) -> Result<Vec<PlaylistRow>, AppError> {
        let rows = self.db().playlists()?;
        Ok(rows
            .into_iter()
            .map(|p| PlaylistRow {
                id: p.id,
                name: p.name,
                items: p.items,
                duration_ms: p.duration_ms,
                cover_paths: p.covers.iter().map(|h| self.art_file(h)).collect(),
            })
            .collect())
    }

    /// Playlist `id`'s page; null if there's no such playlist.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn playlist_page(&self, id: i64) -> Result<Option<PlaylistPage>, AppError> {
        let Some(p) = self.db().playlist_page(id)? else {
            return Ok(None);
        };
        Ok(Some(PlaylistPage {
            id: p.id,
            name: p.name,
            entries: p
                .entries
                .into_iter()
                .map(|e| PlaylistEntry {
                    id: e.id,
                    is_album: e.is_album,
                    album_id: e.album_id,
                    track_id: e.track_id,
                    missing: e.missing,
                    title: e.title,
                    artist: e.artist,
                    album: e.album,
                    year: e.year,
                    track_count: e.track_count,
                    duration_ms: e.duration_ms,
                    cover_path: e.cover.map(|h| self.art_file(&h)),
                })
                .collect(),
        }))
    }

    /// A new, empty playlist (PLS-1); its id.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn create_playlist(&self, name: &str) -> Result<i64, AppError> {
        Ok(self.db().create_playlist(name, now_secs())?)
    }

    /// Renames playlist `id` (PLS-1).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<(), AppError> {
        self.db().rename_playlist(id, name)?;
        self.with_player(0, Player::playlists_changed);
        Ok(())
    }

    /// Deletes playlist `id` (PLS-1); queued, it plays on as it was.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn delete_playlist(&self, id: i64) -> Result<(), AppError> {
        Ok(self.db().delete_playlist(id)?)
    }

    /// Adds `items` at the end of playlist `id` (PLS-3); how many were added.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn add_to_playlist(&self, id: i64, items: Vec<PlaylistItem>) -> Result<u32, AppError> {
        let items: Vec<playlist::Item> = items
            .into_iter()
            .map(|i| match i {
                PlaylistItem::Album { id } => playlist::Item::Album(id),
                PlaylistItem::Track { id } => playlist::Item::Track(id),
            })
            .collect();
        let added = self.db().add_to_playlist(id, &items)?;
        self.with_player(0, Player::playlists_changed);
        Ok(added)
    }

    /// Removes entries `entries` from playlist `id` (PLS-3).
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands lists over owned"
    )]
    pub fn remove_playlist_entries(&self, id: i64, entries: Vec<i64>) -> Result<(), AppError> {
        self.db().remove_entries(id, &entries)?;
        self.with_player(0, Player::playlists_changed);
        Ok(())
    }

    /// Moves entries `entries` of playlist `id` one place up or down (PLS-3).
    ///
    /// # Errors
    /// If SQLite fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI hands lists over owned"
    )]
    pub fn move_playlist_entries(
        &self,
        id: i64,
        entries: Vec<i64>,
        up: bool,
    ) -> Result<(), AppError> {
        self.db().move_entries(id, &entries, up)?;
        self.with_player(0, Player::playlists_changed);
        Ok(())
    }

    /// After a restore, once the folders are picked again and scanned: matches the saved
    /// track references to the library by path, else content hash, and reports what was
    /// found (BAK-4, BAK-5).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn rematch(&self) -> Result<MatchReport, AppError> {
        let report = self.db().rematch()?;
        self.with_player(0, Player::playlists_changed);
        Ok(report.into())
    }

    /// Writes the user's data (playlists, edits, settings) to `path`, a new file, for the
    /// app to copy where the user chose (BAK-6).
    ///
    /// # Errors
    /// If SQLite fails or `path` exists.
    pub fn export_userdata(&self, path: &str) -> Result<(), AppError> {
        Ok(self.db().export_userdata(Path::new(path))?)
    }

    /// Replaces the playlists, edits and settings with those of the export at `path` (a
    /// copy: it's migrated in place), and plays on with them (BAK-6). The rematch follows
    /// the next scan, as after a restore.
    ///
    /// # Errors
    /// If `path` isn't a groovist export, a newer groovist wrote it, or SQLite fails.
    pub fn import_userdata(&self, path: &str) -> Result<(), AppError> {
        let replaygain = {
            let mut db = self.db();
            db.import_userdata(Path::new(path))?;
            // Done: a failed read now mustn't say the import failed (defaults instead).
            ReplayGain::from_settings(
                db.setting(gain::MODE_KEY).ok().flatten().as_deref(),
                db.setting(gain::PREAMP_KEY).ok().flatten().as_deref(),
            )
        };
        self.level.set(replaygain);
        self.with_player(0, Player::playlists_changed);
        Ok(())
    }

    /// Adds a picked folder, or updates its URI if it was picked before.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn add_folder(&self, folder: MusicFolder) -> Result<(), AppError> {
        let now = now_secs();
        let folder = Folder {
            doc_id: folder.doc_id,
            tree_uri: folder.tree_uri,
        };
        Ok(self.db().add_folder(&folder, now)?)
    }

    /// The picked folders, oldest first.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn folders(&self) -> Result<Vec<MusicFolder>, AppError> {
        Ok(self
            .db()
            .folders()?
            .into_iter()
            .map(|f| MusicFolder {
                doc_id: f.doc_id,
                tree_uri: f.tree_uri,
            })
            .collect())
    }

    /// Removes a folder and its tracks from the library.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn remove_folder(&self, doc_id: &str) -> Result<(), AppError> {
        Ok(self.db().remove_folder(doc_id)?)
    }

    /// Rebuilds the albums and album artists from the tracks' tags (LIB-5 to LIB-13). Call
    /// after a scan or a folder's removal.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn regroup(&self) -> Result<(), AppError> {
        {
            let mut db = self.db();
            db.regroup()?;
            // After the regroup: it keeps every edited field's file values, which expiry
            // compares with.
            if db.expire_written(now_secs() - groovist_core::edit::WRITTEN_KEPT_SECS)? > 0 {
                db.regroup()?;
            }
            self.art.prune(&db)?;
        }
        // The queue follows the library (and is restored, if it was waiting for one).
        self.with_player(0, Player::library_changed);
        Ok(())
    }

    /// Whether files with no album and no artist are shown, as one unknown album; hidden by
    /// default.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn show_unknown(&self) -> Result<bool, AppError> {
        Ok(self.db().setting(group::SHOW_UNKNOWN)?.as_deref() == Some("1"))
    }

    /// Shows or hides the unknown album, and regroups.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_show_unknown(&self, show: bool) -> Result<(), AppError> {
        self.db()
            .set_setting(group::SHOW_UNKNOWN, if show { "1" } else { "0" })?;
        self.regroup()
    }

    /// The images albums without a cover would use, not read yet: the scan reads them
    /// with [`App::scan_file`], then calls [`App::regroup`] again.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn wanted_art(&self) -> Result<Vec<WantedImage>, AppError> {
        Ok(self
            .db()
            .wanted_art()?
            .into_iter()
            .map(|(folder, rel_path)| WantedImage { folder, rel_path })
            .collect())
    }

    /// Every album in the grid's order, in sections. `ascending` is the arrow: ↑ oldest
    /// first, A to Z; ↓ newest first, Z to A.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn albums(&self, sort: AlbumSort, ascending: bool) -> Result<Vec<AlbumSection>, AppError> {
        let sections = self.db().albums(sort.into(), ascending)?;
        Ok(sections
            .into_iter()
            .map(|s| AlbumSection {
                header: header(s.header),
                albums: s.albums.into_iter().map(|a| self.tile(a)).collect(),
            })
            .collect())
    }

    /// An album's page; null if it's gone (a rescan removed it).
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn album_page(&self, id: i64) -> Result<Option<AlbumPage>, AppError> {
        let Some(p) = self.db().album_page(id)? else {
            return Ok(None);
        };
        let multi_disc = p.tracks.iter().any(|t| t.disc != 1);
        Ok(Some(AlbumPage {
            id: p.id,
            title: p.title,
            artist: p.artist,
            artist_id: p.artist_id,
            compilation: p.compilation,
            year: p.year,
            release_year: p.release_year,
            release_type: p.release_type,
            duration_ms: p.duration_ms,
            cover_path: p
                .cover
                .map(|h| self.art.path(&h).to_string_lossy().into_owned()),
            codec: p.format.codec,
            bit_depth: p.format.bit_depth,
            sample_rate: p.format.sample_rate,
            multi_disc,
            tracks: p
                .tracks
                .into_iter()
                .map(|t| TrackRow {
                    id: t.id,
                    disc: t.disc,
                    number: t.number,
                    title: t.title,
                    artist: t.artist,
                    duration_ms: t.duration_ms,
                })
                .collect(),
        }))
    }

    /// Every album artist, by sort name, with letter headers.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn artists(&self) -> Result<Vec<ArtistRow>, AppError> {
        let rows = self.db().artists()?;
        Ok(rows.into_iter().map(|a| self.artist_row(a)).collect())
    }

    /// Albums, artists and tracks holding every word of `query`, case and accents ignored.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn search(&self, query: &str) -> Result<SearchResults, AppError> {
        let found = self.db().search(query)?;
        Ok(SearchResults {
            albums: found.albums.into_iter().map(|a| self.tile(a)).collect(),
            artists: found
                .artists
                .into_iter()
                .map(|a| self.artist_row(a))
                .collect(),
            tracks: found
                .tracks
                .into_iter()
                .map(|t| TrackHit {
                    id: t.id,
                    title: t.title,
                    artist: t.artist,
                    album_id: t.album_id,
                    album_title: t.album_title,
                    cover_path: t.cover.map(|h| self.art_file(&h)),
                })
                .collect(),
        })
    }

    /// What “play X” plays (AUT-7); null if nothing matches.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn voice(&self, query: &str) -> Result<Option<VoicePick>, AppError> {
        Ok(self.db().voice(query)?.map(|v| match v {
            library::Voice::Library => VoicePick::Library,
            library::Voice::Album(id) => VoicePick::Album { id },
            library::Voice::Artist(id) => VoicePick::Artist { id },
            library::Voice::Track { album, track } => VoicePick::Track { album, track },
        }))
    }

    /// An artist's page; null if it's gone. `ascending`: oldest first, else newest first.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn artist_page(&self, id: i64, ascending: bool) -> Result<Option<ArtistPage>, AppError> {
        let Some(p) = self.db().artist_page(id, ascending)? else {
            return Ok(None);
        };
        Ok(Some(ArtistPage {
            id: p.id,
            name: p.name,
            sections: p
                .sections
                .into_iter()
                .map(|(group, albums)| ReleaseSection {
                    group: match group {
                        library::ReleaseGroup::Albums => ReleaseGroup::Albums,
                        library::ReleaseGroup::Eps => ReleaseGroup::Eps,
                        library::ReleaseGroup::Singles => ReleaseGroup::Singles,
                        library::ReleaseGroup::Live => ReleaseGroup::Live,
                        library::ReleaseGroup::Compilations => ReleaseGroup::Compilations,
                        library::ReleaseGroup::AppearsOn => ReleaseGroup::AppearsOn,
                    },
                    albums: albums.into_iter().map(|a| self.tile(a)).collect(),
                })
                .collect(),
            album_count: p.album_count,
            first_year: p.first_year,
            last_year: p.last_year,
            duration_ms: p.duration_ms,
        }))
    }
    /// Starts the player (the playback service, once): audio goes out through AAudio, and
    /// `opener` opens the files.
    ///
    /// # Errors
    /// If its thread can't be started.
    pub fn start_player(
        &self,
        events: Arc<dyn PlayerEvents>,
        opener: Arc<dyn FileOpener>,
    ) -> Result<(), AppError> {
        self.start_player_with(events, opener, Box::new(default_sink))
    }

    /// Plays album `album` from track `track` (its first if null), replacing the current
    /// block (QUE-1); play/pause is unchanged. Returns the command's number (see
    /// [`PlayerState::last_command`]); 0 if the player isn't started.
    pub fn play_album(&self, album: i64, track: Option<i64>) -> u64 {
        self.with_player(0, |p| p.play_albums(vec![album], track))
    }

    /// Plays albums `albums`, one block each, replacing the current block (QUE-1).
    pub fn play_albums(&self, albums: Vec<i64>) -> u64 {
        self.with_player(0, |p| p.play_albums(albums, None))
    }

    /// `play next` (QUE-2): albums `albums` right after the current block.
    pub fn play_next(&self, albums: Vec<i64>) -> u64 {
        self.with_player(0, |p| p.play_next(Source::Albums(albums)))
    }

    /// `add to queue` (QUE-3): albums `albums` at the end.
    pub fn add_to_queue(&self, albums: Vec<i64>) -> u64 {
        self.with_player(0, |p| p.add(Source::Albums(albums)))
    }

    /// `play` on playlist `id` (QUE-4): it replaces the current block, from entry `entry`
    /// (a tapped one; its start if null, gone or missing).
    pub fn play_playlist(&self, id: i64, entry: Option<i64>) -> u64 {
        self.with_player(0, |p| p.play_playlist(id, entry))
    }

    /// `play next` on playlist `id` (QUE-2).
    pub fn play_playlist_next(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.play_next(Source::Playlist(id)))
    }

    /// `add to queue` on playlist `id` (QUE-3).
    pub fn add_playlist_to_queue(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.add(Source::Playlist(id)))
    }

    /// `play` on song `id` alone (from search): it replaces the current block.
    pub fn play_track(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.play_track(id))
    }

    /// `play next` on song `id` alone (QUE-2).
    pub fn play_track_next(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.play_next(Source::Track(id)))
    }

    /// `add to queue` on song `id` alone (QUE-3).
    pub fn add_track_to_queue(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.add(Source::Track(id)))
    }

    /// `shuffle songs` (QUE-5) of playlist `id`.
    pub fn shuffle_playlist_songs(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.shuffle(Shuffle::Songs, View::Playlist(id)))
    }

    /// `shuffle albums` (QUE-6) of playlist `id`: its entries shuffled.
    pub fn shuffle_playlist_albums(&self, id: i64) -> u64 {
        self.with_player(0, |p| p.shuffle(Shuffle::Albums, View::Playlist(id)))
    }

    /// `shuffle songs` (QUE-5) of artist `artist`'s, or the whole library (null).
    pub fn shuffle_songs(&self, artist: Option<i64>) -> u64 {
        self.with_player(0, |p| p.shuffle(Shuffle::Songs, view(artist)))
    }

    /// `shuffle albums` (QUE-6) of artist `artist`'s, or the whole library (null).
    pub fn shuffle_albums(&self, artist: Option<i64>) -> u64 {
        self.with_player(0, |p| p.shuffle(Shuffle::Albums, view(artist)))
    }

    /// `next album` (QUE-9): the next block's start.
    pub fn next_album(&self) -> u64 {
        self.with_player(0, Player::next_album)
    }

    pub fn play(&self) -> u64 {
        self.with_player(0, Player::play)
    }

    pub fn pause(&self) -> u64 {
        self.with_player(0, Player::pause)
    }

    /// An output device came or went: a stream on the wrong device reopens on the one
    /// Android routes to now, so the signal path names it (DET-4, DET-5).
    pub fn outputs_changed(&self, change: OutputChange) -> u64 {
        self.with_player(0, |p| p.outputs_changed(change))
    }

    pub fn seek_to(&self, ms: u64) -> u64 {
        self.with_player(0, |p| p.seek_to(ms))
    }

    /// Fine scrubbing's sound (PLY-12): the track heard follows [`App::scrub_to`] from `ms`,
    /// and playback holds until a seek (to where the finger let go) or [`App::scrub_end`].
    pub fn scrub_start(&self, ms: u64) -> u64 {
        self.with_player(0, |p| p.scrub_start(ms))
    }

    /// The scrubbing finger is at `ms`.
    pub fn scrub_to(&self, ms: u64) -> u64 {
        self.with_player(0, |p| p.scrub_to(ms))
    }

    /// Ends a scrub: playback goes on from `at` into track `track` (where the finger let go,
    /// if that track still plays), or where it was held.
    pub fn scrub_end(&self, at: Option<u64>, track: i64) -> u64 {
        self.with_player(0, |p| p.scrub_end(at, track))
    }

    /// The next track, into the next block at a block's end; nothing at the last.
    pub fn next_track(&self) -> u64 {
        self.with_player(0, Player::next)
    }

    /// The track before in the block, or this one's start once it has played 3 s (or is the
    /// block's first).
    pub fn previous_track(&self) -> u64 {
        self.with_player(0, Player::previous)
    }

    /// Track `index` of block `block` (a [`QueueItem`]'s); blocks before it leave the queue.
    pub fn skip_to(&self, block: u64, index: u32) -> u64 {
        self.with_player(0, |p| p.skip_to(block, index))
    }

    /// The queue screen's `remove` (QUE-8): blocks `ids` leave the queue; the current one
    /// going, playback goes on from the next one's start.
    pub fn remove_blocks(&self, ids: Vec<u64>) -> u64 {
        self.with_player(0, |p| p.remove(ids))
    }

    /// The queue screen's `play next` (QUE-8): blocks `ids` move right after the current
    /// one.
    pub fn move_blocks_next(&self, ids: Vec<u64>) -> u64 {
        self.with_player(0, |p| p.move_next(ids))
    }

    /// The whole queue for the queue screen (QUE-8); refetch it when
    /// [`PlayerState::queue_version`] changes.
    ///
    /// # Errors
    /// If the library can't be read.
    pub fn queue_view(&self) -> Result<QueueView, AppError> {
        let snapshot = self.with_player(player::Snapshot::default(), Player::queue);
        let queue = &snapshot.queue;
        let Some((pos, _)) = queue.current() else {
            return Ok(QueueView {
                version: snapshot.version,
                blocks: Vec::new(),
                tracks: Vec::new(),
                current: None,
            });
        };
        let first = &queue.blocks()[0];
        // The current block's tracks around the current one (a library shuffle can hold
        // tens of thousands).
        let from = pos.track.saturating_sub(EXPANDED_BEFORE);
        let upto = (pos.track + EXPANDED_AFTER).min(first.tracks.len());
        let shown = &first.tracks[from..upto];
        // Each album block as its first track has it (title, artist, cover); a playlist with
        // the covers of its first entries' first tracks, for a mosaic.
        let firsts: Vec<i64> = queue.blocks().iter().flat_map(cover_tracks).collect();
        let db = self.db();
        let known: HashMap<i64, QueueTrack> = db
            .queued_tracks(&[shown, &firsts].concat())?
            .into_iter()
            .map(|t| (t.id, queue_track(t, &self.art)))
            .collect();
        let mut names: HashMap<i64, String> = HashMap::new();
        for b in queue.blocks() {
            if let BlockKind::Playlist { id, .. } = b.kind
                && let Some(name) = db.playlist_name(id)?
            {
                names.insert(id, name);
            }
        }
        drop(db);
        let blocks = queue
            .blocks()
            .iter()
            .map(|b| queue_block(b, &known, &names))
            .collect();
        // Tracks gone from the library since they were queued are left out.
        let tracks: Vec<QueueItem> = shown
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                Some(QueueItem {
                    block: first.id,
                    index: u32::try_from(from + i).ok()?,
                    track: known.get(id)?.clone(),
                })
            })
            .collect();
        let current = tracks
            .iter()
            .position(|t| usize::try_from(t.index).is_ok_and(|i| i == pos.track))
            .and_then(|i| u32::try_from(i).ok());
        Ok(QueueView {
            version: snapshot.version,
            blocks,
            tracks,
            current,
        })
    }

    /// The player's last published state; idle before it's started.
    pub fn player_state(&self) -> Option<PlayerState> {
        self.with_player(None, |p| Some(p.state()))
    }

    /// How many tracks the library holds.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn track_count(&self) -> Result<u64, AppError> {
        Ok(self.db().track_count()?)
    }

    /// Takes the whole listing of the picked folder `folder` (its key): forgets
    /// tracks no longer in it and returns the paths of the audio and `.lrc` files to read, new or
    /// changed (LIB-3). Pass each to [`App::scan_file`].
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn plan_scan(
        &self,
        folder: &str,
        entries: Vec<ScanEntry>,
    ) -> Result<Vec<String>, AppError> {
        let docs: Vec<(String, String)> = entries
            .iter()
            .map(|e| (e.rel_path.clone(), e.doc_id.clone()))
            .collect();
        let entries: Vec<scan::Entry> = entries.into_iter().map(Into::into).collect();
        let mut db = self.db();
        db.note_documents(folder, &docs)?;
        Ok(db.plan_scan(folder, &entries)?)
    }

    /// Reads the file open as `fd` and stores it as `entry` of `folder`. Returns false if
    /// it isn't readable audio (it's then skipped until it changes); fails, storing
    /// nothing, if reading failed in a way that may pass (an I/O error). The caller keeps `fd`
    /// open for the call and closes it after. Safe on several threads at once: the file is
    /// read before the database is locked.
    ///
    /// # Errors
    /// If `fd` isn't an open file, reading fails with an I/O error, or SQLite fails.
    pub fn scan_file(&self, folder: &str, entry: ScanEntry, fd: RawFd) -> Result<bool, AppError> {
        let entry = scan::Entry::from(entry);
        if art::is_image(&entry.rel_path) {
            return self.scan_image(folder, &entry, borrow_file(fd)?);
        }
        if groovist_core::lyrics::is_lyrics_file(&entry.rel_path) {
            return self.scan_lyrics(folder, &entry, borrow_file(fd)?);
        }
        let mut read = scan::read(borrow_file(fd)?);
        if let Ok(track) = &mut read {
            track.cover = match track.picture.take().map(|p| self.art.store(&p)) {
                Some(Ok(hash)) => Some(hash),
                // Not stored: the next scan tries again.
                Some(Err(ArtError::Io(e))) => return Err(AppError::Read(e.to_string())),
                // A cover that won't decode is no reason to lose the track: it has none.
                Some(Err(ArtError::Image(_))) | None => None,
            };
        }
        let mut db = self.db();
        match read {
            Ok(track) => {
                db.store_track(folder, &entry, &track)?;
                Ok(true)
            }
            // Not stored: what was there stays, and the next scan tries again.
            Err(e) if e.is_transient() => Err(AppError::Read(e.to_string())),
            Err(_) => {
                db.store_unreadable(folder, &entry)?;
                Ok(false)
            }
        }
    }
}

impl App {
    /// A thumbnail's file path.
    fn art_file(&self, hash: &[u8]) -> String {
        self.art.path(hash).to_string_lossy().into_owned()
    }

    fn artist_row(&self, a: library::ArtistRow) -> ArtistRow {
        ArtistRow {
            id: a.id,
            name: a.name,
            header: header(a.header),
            album_count: a.album_count,
            image_path: a.image.map(|h| self.art_file(&h)),
            cover_paths: a.covers.iter().map(|h| self.art_file(h)).collect(),
        }
    }

    fn tile(&self, a: library::AlbumTile) -> AlbumTile {
        AlbumTile {
            id: a.id,
            title: a.title,
            artist: a.artist,
            year: a.year,
            cover_path: a.cover.map(|h| self.art_file(&h)),
            track_count: a.track_count,
            duration_ms: a.duration_ms,
        }
    }

    /// [`App::scan_file`] for a `.lrc` file: its text stored (UTF-8, or UTF-16 with a byte
    /// order mark), unless it's too long to be lyrics.
    fn scan_lyrics(&self, folder: &str, entry: &scan::Entry, file: File) -> Result<bool, AppError> {
        use groovist_core::lyrics::MAX_FILE;
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| AppError::Read(e.to_string()))?;
        let mut db = self.db();
        if bytes.len() as u64 > MAX_FILE {
            db.store_unreadable(folder, entry)?;
            return Ok(false);
        }
        db.store_lyrics_file(folder, entry, &groovist_core::lyrics::decode(&bytes))?;
        Ok(true)
    }

    /// [`App::scan_file`] for a folder image: its thumbnail is made, then its hash stored.
    fn scan_image(&self, folder: &str, entry: &scan::Entry, file: File) -> Result<bool, AppError> {
        /// Larger than any real cover: past it, the file isn't read.
        const MAX: u64 = 32 << 20;
        let mut bytes = Vec::new();
        file.take(MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| AppError::Read(e.to_string()))?;
        let stored = if bytes.len() as u64 > MAX {
            None
        } else {
            match self.art.store(&bytes) {
                Ok(hash) => Some(hash),
                Err(ArtError::Io(e)) => return Err(AppError::Read(e.to_string())),
                Err(ArtError::Image(_)) => None,
            }
        };
        let mut db = self.db();
        if let Some(hash) = stored {
            db.store_image(folder, entry, &hash)?;
            Ok(true)
        } else {
            db.store_unreadable(folder, entry)?;
            Ok(false)
        }
    }
}

fn header(h: library::Header) -> AlbumHeader {
    match h {
        library::Header::Year(year) => AlbumHeader::Year { year },
        library::Header::Undated => AlbumHeader::Undated,
        library::Header::Letter(letter) => AlbumHeader::Letter { letter },
        library::Header::Symbol => AlbumHeader::Symbol,
        library::Header::Artist(name, letter) => AlbumHeader::Artist { name, letter },
        library::Header::Compilations => AlbumHeader::Compilations,
        library::Header::UnknownArtist => AlbumHeader::UnknownArtist,
    }
}

/// A file of our own on the same open file as `fd`, which the caller keeps open and
/// closes: closing ours leaves theirs open.
fn borrow_file(fd: RawFd) -> std::io::Result<File> {
    if fd < 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not a file descriptor: {fd}"),
        ));
    }
    // SAFETY: the caller keeps `fd` open for the whole call (see `App::scan_file`), and
    // it isn't -1, so it may be borrowed for this statement; the duplicate is our own.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
    Ok(File::from(borrowed.try_clone_to_owned()?))
}

impl App {
    /// The database. A panic while it was held can't leave it half-written (SQLite rolls
    /// back), so a poisoned lock is still safe to use.
    fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` on the player; `default` before it's started.
    fn with_player<T>(&self, default: T, f: impl FnOnce(&Player) -> T) -> T {
        self.player
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(default, f)
    }

    /// Starts the player with `make_sink` for audio output (tests use a silent one).
    fn start_player_with(
        &self,
        events: Arc<dyn PlayerEvents>,
        opener: Arc<dyn FileOpener>,
        make_sink: player::SinkFactory,
    ) -> Result<(), AppError> {
        let mut player = self.player.lock().unwrap_or_else(PoisonError::into_inner);
        if player.is_some() {
            return Ok(());
        }
        *self.opener.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&opener));
        // A write the app died during: its file goes back as it was before anything plays it.
        let _ = edit::recover(
            &self.spare.lock().unwrap_or_else(PoisonError::into_inner),
            &*opener,
        );
        let store = LibraryStore {
            db: Arc::clone(&self.db),
            art: Arc::clone(&self.art),
            level: Arc::clone(&self.level),
            opener,
        };
        *player = Some(Player::start(Box::new(store), make_sink, events)?);
        Ok(())
    }
}

/// The view a shuffle draws from: an artist's, or the whole library.
/// The time now, in Unix seconds.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn view(artist: Option<i64>) -> View {
    artist.map_or(View::Library, View::Artist)
}

/// The player's library and saved queue.
/// The queue screen's whole queue (QUE-8).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueView {
    /// The [`PlayerState::queue_version`] it shows.
    pub version: u64,
    /// In play order; the first is the current block.
    pub blocks: Vec<QueueBlock>,
    /// The current block's tracks, shown expanded: all of an album's, or a stretch of a
    /// long shuffle's around the current one.
    pub tracks: Vec<QueueItem>,
    /// The current track's index in `tracks`.
    pub current: Option<u32>,
}

/// What “play X” plays (AUT-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VoicePick {
    /// No X: the library's albums, shuffled.
    Library,
    Album {
        id: i64,
    },
    /// An artist's albums, shuffled.
    Artist {
        id: i64,
    },
    /// A song's album, from that song.
    Track {
        album: i64,
        track: i64,
    },
}

/// What a queue block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum QueueBlockKind {
    Album,
    Shuffle,
    Playlist,
    /// One song alone.
    Track,
}

/// A block in the queue screen: an album, a song shuffle, a playlist or a song alone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueBlock {
    pub id: u64,
    pub kind: QueueBlockKind,
    /// An album block's album.
    pub album_id: Option<i64>,
    /// The album's title; a song shuffle's artist or playlist (empty: the whole library);
    /// the playlist's name; the song's title.
    pub title: String,
    /// The album's artist; the song's.
    pub artist: String,
    /// An album's cover; up to four different ones of a playlist's entries, for a mosaic.
    pub cover_paths: Vec<String>,
    pub track_count: u32,
}

/// How many of a queued playlist's first entries its mosaic draws from.
const MOSAIC_ENTRIES: usize = 16;

/// Block `b` as the queue screen shows it, from its tracks' details (`known`) and the queued
/// playlists' names (a deleted one keeps none).
fn queue_block(
    b: &Block,
    known: &HashMap<i64, QueueTrack>,
    names: &HashMap<i64, String>,
) -> QueueBlock {
    let first = b.tracks.first().and_then(|id| known.get(id));
    let (kind, album_id, title, artist) = match &b.kind {
        BlockKind::Album(album) => (
            QueueBlockKind::Album,
            Some(*album),
            first.map_or_default(|t| t.album.clone()),
            first.map_or_default(|t| t.album_artist.clone()),
        ),
        BlockKind::Track => (
            QueueBlockKind::Track,
            None,
            first.map_or_default(|t| t.title.clone()),
            first.map_or_default(|t| {
                if t.artist.is_empty() {
                    &t.album_artist
                } else {
                    &t.artist
                }
                .clone()
            }),
        ),
        BlockKind::Shuffle(artist) => (
            QueueBlockKind::Shuffle,
            None,
            artist.clone().unwrap_or_default(),
            String::new(),
        ),
        BlockKind::Playlist { id, .. } => (
            QueueBlockKind::Playlist,
            None,
            names.get(id).cloned().unwrap_or_default(),
            String::new(),
        ),
    };
    QueueBlock {
        id: b.id,
        kind,
        album_id,
        title,
        artist,
        cover_paths: mosaic(
            cover_tracks(b)
                .iter()
                .filter_map(|id| known.get(id)?.cover_path.clone()),
        ),
        track_count: u32::try_from(b.tracks.len()).unwrap_or(u32::MAX),
    }
}

/// The tracks whose covers block `b` shows in the queue screen: an album's first; a song's; a
/// playlist's first entries' first tracks; none for a song shuffle.
fn cover_tracks(b: &Block) -> Vec<i64> {
    match &b.kind {
        BlockKind::Album(_) | BlockKind::Track => b.tracks.first().copied().into_iter().collect(),
        BlockKind::Playlist { starts, .. } => starts
            .iter()
            .take(MOSAIC_ENTRIES)
            .filter_map(|&i| b.tracks.get(i).copied())
            .collect(),
        BlockKind::Shuffle(_) => Vec::new(),
    }
}

/// The first four different of `paths`.
fn mosaic(paths: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        if out.len() == 4 {
            break;
        }
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// How many of the current block's tracks the queue screen gets before the current one,
/// and from it on.
const EXPANDED_BEFORE: usize = 50;
const EXPANDED_AFTER: usize = 450;

/// A queued track as the player views show it.
fn queue_track(t: QueuedTrack, art: &Art) -> QueueTrack {
    QueueTrack {
        id: t.id,
        title: t.title,
        artist: t.artist,
        album: t.album,
        album_id: t.album_id,
        album_artist: t.album_artist,
        duration_ms: t.duration_ms,
        cover_path: t.cover.map(|h| art.path(&h).to_string_lossy().into_owned()),
    }
}

struct LibraryStore {
    db: Arc<Mutex<Db>>,
    art: Arc<Art>,
    level: Arc<Level>,
    opener: Arc<dyn FileOpener>,
}

impl LibraryStore {
    fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Store for LibraryStore {
    fn album_blocks(&self, ids: &[i64]) -> Result<Vec<NewBlock>, String> {
        self.db().album_blocks(ids).map_err(|e| e.to_string())
    }

    fn shuffle(&self, which: Shuffle, view: View, seed: u64) -> Result<Vec<NewBlock>, String> {
        let db = self.db();
        match which {
            Shuffle::Songs => db.shuffle_songs(view, seed),
            Shuffle::Albums => db.shuffle_albums(view, seed),
        }
        .map_err(|e| e.to_string())
    }

    fn album_now(
        &self,
        block: u64,
        album: i64,
        tracks: &[i64],
    ) -> Result<Option<NewBlock>, String> {
        self.db()
            .album_now(block, album, tracks)
            .map_err(|e| e.to_string())
    }

    fn track_block(&self, id: i64) -> Result<Option<NewBlock>, String> {
        self.db().track_block(id).map_err(|e| e.to_string())
    }

    fn track_now(&self, block: u64, track: i64) -> Result<Option<NewBlock>, String> {
        self.db().track_now(block, track).map_err(|e| e.to_string())
    }

    fn playlist_block(
        &self,
        id: i64,
        seed: Option<u64>,
        part: Part,
    ) -> Result<Option<NewBlock>, String> {
        self.db()
            .playlist_block(id, seed, part)
            .map_err(|e| e.to_string())
    }

    fn playlist_start(&self, id: i64, entry: i64) -> Result<Option<usize>, String> {
        self.db()
            .playlist_start(id, entry)
            .map_err(|e| e.to_string())
    }

    fn tracks(&self, ids: &[i64]) -> Result<Vec<QueueTrack>, String> {
        let tracks = self.db().queued_tracks(ids).map_err(|e| e.to_string())?;
        Ok(tracks
            .into_iter()
            .map(|t| queue_track(t, &self.art))
            .collect())
    }

    fn open(&self, id: i64, in_album: bool) -> Result<Box<dyn Decoder>, String> {
        open_track(&self.db, self.opener.as_ref(), &self.level, id, in_album)
    }

    fn load(&self) -> Result<Option<(Queue, u64)>, String> {
        let mut db = self.db();
        // No tracks yet (a backup restored, the library not rescanned): wait for them, or
        // every saved album would look gone.
        if db.track_count().map_err(|e| e.to_string())? == 0 {
            return Ok(None);
        }
        db.load_queue().map(Some).map_err(|e| e.to_string())
    }

    fn save(&self, queue: &Queue, position_ms: u64) -> Result<(), String> {
        self.db()
            .save_queue(queue, position_ms)
            .map_err(|e| e.to_string())
    }

    fn save_position(&self, queue: &Queue, position_ms: u64) -> Result<(), String> {
        self.db()
            .save_queue_position(queue, position_ms)
            .map_err(|e| e.to_string())
    }
}

/// How many waveforms [`App::waveform`] keeps.
const KEPT_WAVES: usize = 8;

/// Opens track `id` through Kotlin and makes its decoder, gained for playback.
fn open_track(
    db: &Mutex<Db>,
    opener: &dyn FileOpener,
    level: &Arc<Level>,
    id: i64,
    in_album: bool,
) -> Result<Box<dyn Decoder>, String> {
    let gains = db
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .track_gains(id)
        .map_err(|e| e.to_string())?;
    Ok(Box::new(Gained::new(
        Box::new(open_decoder(db, opener, id)?),
        gains,
        in_album,
        Arc::clone(level),
    )))
}

/// Opens track `id` through Kotlin and makes its decoder: in the app (PLY-3), trimming
/// encoder delay and padding (PLY-5).
fn open_decoder(
    db: &Mutex<Db>,
    opener: &dyn FileOpener,
    id: i64,
) -> Result<SymphoniaDecoder, String> {
    let document = db
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .track_document(id)
        .map_err(|e| e.to_string())?;
    let (folder, doc_id) = document.ok_or("not found: rescan the library")?;
    let fd = opener.open(folder, doc_id);
    if fd < 0 {
        return Err("can't open the file".into());
    }
    // SAFETY: `FileOpener::open` gives up a descriptor it opened: nothing else owns it.
    let file = unsafe { File::from_raw_fd(fd) };
    let options = DecodeOptions {
        platform_codecs: false,
        mp4_gapless: true,
    };
    SymphoniaDecoder::open_with(Box::new(file), options).map_err(|e| e.to_string())
}

/// The audio output: AAudio on Android, a silent one elsewhere (tests).
fn default_sink() -> Box<dyn Sink> {
    #[cfg(target_os = "android")]
    return Box::new(tonearm_aaudio::AAudioSink::new());
    #[cfg(not(target_os = "android"))]
    Box::new(tonearm::null::NullSink::new(48_000, 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No paths.
    const NONE: [&str; 0] = [];

    /// A fresh app in its own folders (named `name`, one per test).
    pub(crate) fn app_named(name: &str) -> App {
        App::new(dirs(name)).unwrap()
    }

    pub(crate) fn dirs(name: &str) -> AppConfig {
        let root = std::env::temp_dir().join(format!("groovist-ffi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, lib) = (root.join("files"), root.join("no_backup"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        AppConfig {
            userdata_dir: user.to_string_lossy().into_owned(),
            library_dir: lib.to_string_lossy().into_owned(),
        }
    }

    fn data(name: &str) -> File {
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data");
        File::open(core.join(name)).unwrap()
    }

    fn entry(rel_path: &str) -> ScanEntry {
        ScanEntry {
            rel_path: rel_path.to_owned(),
            size: 1,
            mtime_ms: 1,
            doc_id: format!("doc:{rel_path}"),
        }
    }

    #[test]
    fn a_mosaic_takes_the_first_four_different_covers() {
        let paths = ["a", "a", "b", "c", "b", "d", "e"].map(String::from);
        assert_eq!(mosaic(paths.into_iter()), ["a", "b", "c", "d"]);
    }

    #[test]
    fn scans_files_by_descriptor() {
        use std::os::fd::AsRawFd;
        let app = App::new(dirs("scan")).unwrap();
        let listing = vec![entry("a.flac"), entry("b.flac"), entry("notes.txt")];
        assert_eq!(app.plan_scan("f", listing).unwrap(), ["a.flac", "b.flac"]);
        let good = data("flac16.flac");
        assert!(
            app.scan_file("f", entry("a.flac"), good.as_raw_fd())
                .unwrap()
        );
        let bad = data("broken.flac");
        assert!(
            !app.scan_file("f", entry("b.flac"), bad.as_raw_fd())
                .unwrap()
        );
        // Both remembered: nothing to read until they change.
        assert_eq!(
            app.plan_scan("f", vec![entry("a.flac"), entry("b.flac")])
                .unwrap(),
            NONE
        );
        // The caller's descriptor is still open.
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut &good, &mut rest).unwrap();
    }

    #[test]
    fn makes_thumbnails_of_covers_and_folder_images() {
        use std::os::fd::AsRawFd;
        let config = dirs("art");
        let art_dir = PathBuf::from(&config.library_dir).join("art");
        let app = App::new(config).unwrap();
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://f".into(),
        })
        .unwrap();
        let listing = || {
            vec![
                entry("A/1.flac"),
                entry("B/1.flac"),
                entry("B/cover.png"),
                entry("C/cover.jpg"),
            ]
        };
        assert_eq!(
            app.plan_scan("f", listing()).unwrap(),
            ["A/1.flac", "B/1.flac", "B/cover.png", "C/cover.jpg"]
        );
        assert!(
            app.scan_file("f", entry("A/1.flac"), data("art.flac").as_raw_fd())
                .unwrap()
        );
        assert!(
            app.scan_file("f", entry("B/1.flac"), data("flac16.flac").as_raw_fd())
                .unwrap()
        );
        assert!(
            app.scan_file("f", entry("B/cover.png"), data("cover.png").as_raw_fd())
                .unwrap()
        );
        // Not an image: skipped until it changes.
        assert!(
            !app.scan_file("f", entry("C/cover.jpg"), data("broken.flac").as_raw_fd())
                .unwrap()
        );
        assert_eq!(app.plan_scan("f", listing()).unwrap(), NONE);
        app.regroup().unwrap();
        // The embedded cover and the folder image are the same picture: one thumbnail.
        assert_eq!(std::fs::read_dir(&art_dir).unwrap().count(), 1);
        // Both gone: the thumbnail goes with the next regroup.
        app.plan_scan("f", vec![]).unwrap();
        app.regroup().unwrap();
        assert_eq!(std::fs::read_dir(&art_dir).unwrap().count(), 0);
    }

    #[test]
    fn a_thumbnail_that_cant_be_written_is_tried_again() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::PermissionsExt;
        let config = dirs("art-io");
        let art_dir = PathBuf::from(&config.library_dir).join("art");
        let app = App::new(config).unwrap();
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://f".into(),
        })
        .unwrap();
        let set = |mode| {
            std::fs::set_permissions(&art_dir, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set(0o500);
        let track = app.scan_file("f", entry("1.flac"), data("art.flac").as_raw_fd());
        let image = app.scan_file("f", entry("cover.png"), data("cover.png").as_raw_fd());
        set(0o700);
        assert!(matches!(track, Err(AppError::Read(_))), "{track:?}");
        assert!(matches!(image, Err(AppError::Read(_))), "{image:?}");
        // Nothing stored: both are read again.
        assert_eq!(
            app.plan_scan("f", vec![entry("1.flac"), entry("cover.png")])
                .unwrap(),
            ["1.flac", "cover.png"]
        );
    }

    #[test]
    fn reads_an_album_named_image_once_grouping_wants_it() {
        use std::os::fd::AsRawFd;
        let app = App::new(dirs("wanted")).unwrap();
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://f".into(),
        })
        .unwrap();
        let listing = || vec![entry("A/1.flac"), entry("A/Record.png")];
        // Only the track is read at first; the image is noted.
        assert_eq!(app.plan_scan("f", listing()).unwrap(), ["A/1.flac"]);
        assert!(
            app.scan_file("f", entry("A/1.flac"), data("flac16.flac").as_raw_fd())
                .unwrap()
        );
        app.regroup().unwrap();
        let wanted = WantedImage {
            folder: "f".into(),
            rel_path: "A/Record.png".into(),
        };
        assert_eq!(app.wanted_art().unwrap(), [wanted]);
        assert!(
            app.scan_file("f", entry("A/Record.png"), data("cover.png").as_raw_fd())
                .unwrap()
        );
        app.regroup().unwrap();
        assert_eq!(app.wanted_art().unwrap(), []);
        assert_eq!(app.plan_scan("f", listing()).unwrap(), NONE);
    }

    #[test]
    fn an_album_edit_renames_it_in_place_and_a_revert_restores_it() {
        use std::os::fd::AsRawFd;
        let app = App::new(dirs("edits")).unwrap();
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://f".into(),
        })
        .unwrap();
        app.plan_scan("f", vec![entry("A/1.flac")]).unwrap();
        assert!(
            app.scan_file("f", entry("A/1.flac"), data("art.flac").as_raw_fd())
                .unwrap()
        );
        app.regroup().unwrap();
        let id = app.albums(AlbumSort::Year, true).unwrap()[0].albums[0].id;
        let track = app.album_page(id).unwrap().unwrap().tracks[0].id;

        app.edit_album(id, "ALBUM", vec!["Record (Live)".into()])
            .unwrap();
        // Same id, new title, and the details say where it came from.
        assert_eq!(app.album_page(id).unwrap().unwrap().title, "Record (Live)");
        let album = app.album_tags(id).unwrap().unwrap();
        assert_eq!(
            (
                album[0].field.as_str(),
                album[0].values.clone(),
                album[0].edited
            ),
            ("ALBUM", Some(vec!["Record (Live)".to_owned()]), 1)
        );
        let tags = app.track_tags(track).unwrap().unwrap();
        let tag = tags.iter().find(|t| t.field == "ALBUM").unwrap();
        assert_eq!(
            tag.source,
            edit::TagSource::Library {
                file: vec!["Record".into()],
                written: false
            }
        );
        assert_eq!(tags[0].group, edit::TagGroup::Tags);

        app.edit_track(track, "GENRE", vec!["Jazz".into()]).unwrap();
        app.revert_track(track, Some("GENRE".into())).unwrap();
        app.revert_album(id, None).unwrap();
        assert_eq!(app.album_page(id).unwrap().unwrap().title, "Record");
        let tags = app.track_tags(track).unwrap().unwrap();
        assert!(tags.iter().all(|t| t.source == edit::TagSource::File));
        assert_eq!(app.track_tags(-1).unwrap(), None);
        assert_eq!(app.album_tags(-1).unwrap(), None);
    }

    #[test]
    fn lists_albums_in_sections_with_cover_files() {
        use std::os::fd::AsRawFd;
        let config = dirs("albums");
        let art_dir = PathBuf::from(&config.library_dir).join("art");
        let app = App::new(config).unwrap();
        app.add_folder(MusicFolder {
            doc_id: "f".into(),
            tree_uri: "content://f".into(),
        })
        .unwrap();
        assert_eq!(app.albums(AlbumSort::Year, false).unwrap(), []);
        app.plan_scan("f", vec![entry("A/1.flac")]).unwrap();
        assert!(
            app.scan_file("f", entry("A/1.flac"), data("art.flac").as_raw_fd())
                .unwrap()
        );
        app.regroup().unwrap();
        for (sort, header) in [
            (AlbumSort::Year, AlbumHeader::Year { year: 1999 }),
            (AlbumSort::Title, AlbumHeader::Letter { letter: "R".into() }),
            (
                AlbumSort::Artist,
                AlbumHeader::Artist {
                    name: "Band".into(),
                    letter: Some("B".into()),
                },
            ),
        ] {
            let sections = app.albums(sort, true).unwrap();
            assert_eq!(sections.len(), 1);
            assert_eq!(sections[0].header, header);
            let tile = &sections[0].albums[0];
            assert_eq!((tile.title.as_str(), tile.year), ("Record", Some(1999)));
            let cover = PathBuf::from(tile.cover_path.as_ref().unwrap());
            assert_eq!(cover.parent(), Some(art_dir.as_path()));
            assert!(cover.exists());
        }
        let id = app.albums(AlbumSort::Year, true).unwrap()[0].albums[0].id;
        let page = app.album_page(id).unwrap().unwrap();
        assert_eq!(
            (page.title.as_str(), page.codec.as_deref(), page.bit_depth),
            ("Record", Some("flac"), Some(16))
        );
        assert!(!page.multi_disc);
        assert_eq!(page.tracks.len(), 1);
        assert!(page.cover_path.is_some());
        assert_eq!(app.album_page(id + 1).unwrap(), None);
        let artists = app.artists().unwrap();
        assert_eq!(artists.len(), 1);
        assert_eq!(
            (artists[0].name.as_str(), artists[0].album_count),
            ("Band", 1)
        );
        assert_eq!(
            artists[0].header,
            AlbumHeader::Letter { letter: "B".into() }
        );
        assert_eq!(artists[0].cover_paths.len(), 1);
        let page = app.artist_page(artists[0].id, true).unwrap().unwrap();
        assert_eq!(page.sections[0].group, ReleaseGroup::Albums);
        assert_eq!(page.sections[0].albums[0].title, "Record");
        assert_eq!(app.artist_page(artists[0].id + 1, true).unwrap(), None);
        let found = app.search("band").unwrap();
        assert_eq!(found.albums[0].title, "Record");
        assert_eq!(found.artists[0].name, "Band");
        let track = &app.album_page(id).unwrap().unwrap().tracks[0].title;
        let found = app.search(track).unwrap();
        assert_eq!(found.tracks[0].album_title, "Record");
        assert!(found.tracks[0].cover_path.is_some());
        let voice = [
            app.voice("record").unwrap(),
            app.voice("band").unwrap(),
            app.voice("").unwrap(),
            app.voice("zzz").unwrap(),
        ];
        let band = Some(VoicePick::Artist { id: artists[0].id });
        let all = [
            Some(VoicePick::Album { id }),
            band,
            Some(VoicePick::Library),
            None,
        ];
        assert_eq!(voice, all);
    }

    #[test]
    fn keeps_folders_and_counts_tracks() {
        use std::os::fd::AsRawFd;
        let app = App::new(dirs("folders")).unwrap();
        let music = || MusicFolder {
            doc_id: "primary:Music".to_owned(),
            tree_uri: "content://tree".to_owned(),
        };
        app.add_folder(music()).unwrap();
        let folders = app.folders().unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].doc_id, "primary:Music");
        assert_eq!(folders[0].tree_uri, "content://tree");
        let file = data("mp3.mp3");
        assert!(
            app.scan_file("primary:Music", entry("a.mp3"), file.as_raw_fd())
                .unwrap()
        );
        assert_eq!(app.track_count().unwrap(), 1);
        app.regroup().unwrap();
        assert!(!app.show_unknown().unwrap());
        app.set_show_unknown(true).unwrap();
        assert!(app.show_unknown().unwrap());
        app.remove_folder("primary:Music").unwrap();
        assert!(app.folders().unwrap().is_empty());
        assert_eq!(app.track_count().unwrap(), 0);
    }

    #[test]
    fn an_io_error_keeps_the_track_and_is_retried() {
        use std::os::fd::AsRawFd;
        let app = App::new(dirs("ioerr")).unwrap();
        let good = data("flac16.flac");
        assert!(
            app.scan_file("f", entry("a.flac"), good.as_raw_fd())
                .unwrap()
        );
        // A directory reads with an I/O error, like a storage failure would.
        let dir = File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
        let Err(err) = app.scan_file("f", entry("a.flac"), dir.as_raw_fd()) else {
            panic!("read a directory as audio");
        };
        assert!(err.to_string().starts_with("reading a file: "), "{err}");
        assert_eq!(app.track_count().unwrap(), 1);
    }

    #[test]
    fn a_negative_descriptor_is_an_error() {
        let app = App::new(dirs("badfd")).unwrap();
        let Err(err) = app.scan_file("f", entry("a.flac"), -1) else {
            panic!("read from fd -1");
        };
        assert!(err.to_string().starts_with("file: "), "{err}");
    }

    #[test]
    fn version_matches_core() {
        assert_eq!(super::version(), groovist_core::version());
    }

    #[test]
    fn opens_and_keeps_settings() {
        let config = dirs("open");
        let user = PathBuf::from(&config.userdata_dir);
        let app = App::new(config).unwrap();
        assert_eq!(app.setting("accent").unwrap(), None);
        app.set_setting("accent", "blue").unwrap();
        assert_eq!(app.setting("accent").unwrap().as_deref(), Some("blue"));
        assert!(user.join("userdata.db").exists());
    }

    #[test]
    fn a_covers_accent_as_rgb() {
        let config = dirs("cover-accent");
        let path = PathBuf::from(&config.library_dir).join("c.png");
        let app = App::new(config).unwrap();
        image::RgbImage::from_pixel(8, 8, image::Rgb([240, 150, 9]))
            .save(&path)
            .unwrap();
        assert_eq!(
            app.cover_accent(path.to_string_lossy().into_owned())
                .unwrap(),
            Some(0xF0_96_09)
        );
        image::RgbImage::from_pixel(8, 8, image::Rgb([90, 90, 90]))
            .save(&path)
            .unwrap();
        assert_eq!(
            app.cover_accent(path.to_string_lossy().into_owned())
                .unwrap(),
            None
        );
        assert!(app.cover_accent("/nowhere.png".into()).is_err());
    }

    #[test]
    fn replaygain_settings_are_kept() {
        let config = dirs("replaygain");
        let again = AppConfig {
            userdata_dir: config.userdata_dir.clone(),
            library_dir: config.library_dir.clone(),
        };
        let app = App::new(config).unwrap();
        assert_eq!(
            app.replaygain().unwrap(),
            ReplayGain {
                mode: ReplayGainMode::Smart,
                preamp_db: 0
            }
        );
        app.set_replaygain(ReplayGain {
            mode: ReplayGainMode::Album,
            preamp_db: 40,
        })
        .unwrap();
        drop(app);
        // Read back by the next start, the preamp held to its range.
        let app = App::new(again).unwrap();
        assert_eq!(
            app.replaygain().unwrap(),
            ReplayGain {
                mode: ReplayGainMode::Album,
                preamp_db: 12
            }
        );
    }

    #[test]
    fn an_unopenable_database_is_an_error_with_a_message() {
        let config = AppConfig {
            userdata_dir: "/nonexistent/groovist".to_owned(),
            library_dir: "/nonexistent/groovist".to_owned(),
        };
        let Err(err) = App::new(config) else {
            panic!("opened a database in a missing directory");
        };
        assert!(err.to_string().starts_with("database: "), "{err}");
    }

    #[test]
    fn crash_reports_round_trip() {
        let dir = std::env::temp_dir()
            .join(format!("groovist-ffi-crash-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 0);
        record_jvm_crash(dir.clone(), "java.lang.Error: boom").unwrap();
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 1);
        assert!(
            export_crash_reports(dir.clone())
                .unwrap()
                .contains("java.lang.Error: boom")
        );
        clear_crash_reports(dir.clone()).unwrap();
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 0);
        // A file where the directory should be: every call reports it.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "x").unwrap();
        let err = record_jvm_crash(dir.clone(), "").unwrap_err();
        assert!(err.to_string().starts_with("file: "), "{err}");
        assert!(crash_report_count(dir.clone()).is_err());
        assert!(export_crash_reports(dir.clone()).is_err());
        assert!(clear_crash_reports(dir.clone()).is_err());
        std::fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn installed_capture_records_a_panic() {
        let dir = std::env::temp_dir()
            .join(format!("groovist-ffi-hook-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        install_crash_capture(dir.clone());
        let joined = std::thread::spawn(|| panic!("ffi test panic")).join();
        // Back to the default hook, so other tests' panics aren't recorded.
        drop(std::panic::take_hook());
        assert!(joined.is_err());
        assert!(
            export_crash_reports(dir)
                .unwrap()
                .contains("ffi test panic")
        );
    }

    #[test]
    fn a_poisoned_lock_still_gives_the_database() {
        let app = App::new(dirs("poison")).unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = app.db.lock().unwrap();
            panic!("poison the lock");
        }));
        assert!(app.db.is_poisoned());
        app.set_setting("k", "v").unwrap();
    }

    /// The player, end to end: files scanned into the library, played as an album through
    /// a silent output at real-time pace.
    mod playback {
        use super::*;
        use std::path::Path;
        use std::time::{Duration, Instant};

        /// A 16-bit stereo WAV of `ms` of a tone at `rate`.
        fn write_wav(path: &Path, rate: u32, ms: u32) {
            let frames = rate * ms / 1000;
            let mut b = Vec::new();
            let data = frames * 4;
            b.extend(b"RIFF");
            b.extend((36 + data).to_le_bytes());
            b.extend(b"WAVEfmt ");
            b.extend(16u32.to_le_bytes());
            b.extend(1u16.to_le_bytes());
            b.extend(2u16.to_le_bytes());
            b.extend(rate.to_le_bytes());
            b.extend((rate * 4).to_le_bytes());
            b.extend(4u16.to_le_bytes());
            b.extend(16u16.to_le_bytes());
            b.extend(b"data");
            b.extend(data.to_le_bytes());
            for i in 0..frames {
                #[expect(clippy::cast_possible_truncation, reason = "within ±8000")]
                let v = ((f64::from(i) * 0.05).sin() * 8000.0) as i16;
                b.extend(v.to_le_bytes());
                b.extend(v.to_le_bytes());
            }
            std::fs::write(path, b).unwrap();
        }

        #[derive(Default)]
        struct Events {
            states: Mutex<Vec<PlayerState>>,
            errors: Mutex<Vec<String>>,
        }

        impl PlayerEvents for Events {
            fn player_state(&self, state: PlayerState) {
                self.states.lock().unwrap().push(state);
            }
            fn playback_error(&self, message: String) {
                self.errors.lock().unwrap().push(message);
            }
        }

        /// Opens documents as files under `root` (their ID is their path); IDs starting
        /// with `bad` can't be opened.
        struct Opener(PathBuf);

        impl FileOpener for Opener {
            fn open(&self, _folder: String, doc_id: String) -> i32 {
                use std::os::fd::IntoRawFd;
                if doc_id.starts_with("bad") {
                    return -1;
                }
                File::open(self.0.join(doc_id)).map_or(-1, IntoRawFd::into_raw_fd)
            }
            fn open_for_writing(&self, _folder: String, doc_id: String) -> i32 {
                use std::os::fd::IntoRawFd;
                if doc_id.starts_with("bad") {
                    return -1;
                }
                File::options()
                    .read(true)
                    .write(true)
                    .open(self.0.join(doc_id))
                    .map_or(-1, IntoRawFd::into_raw_fd)
            }
            fn finish_writing(&self, fd: i32) -> bool {
                use std::os::fd::FromRawFd;
                // SAFETY: a descriptor `open_for_writing` gave up.
                drop(unsafe { File::from_raw_fd(fd) });
                true
            }
        }

        /// An app whose library holds one album of `tracks` (name, rate, ms), and its
        /// player started. Returns the album's id.
        fn album(name: &str, tracks: &[(&str, u32, u32)]) -> (App, Arc<Events>, i64) {
            album_with(
                name,
                tracks,
                Box::new(|| Box::new(tonearm::null::NullSink::new(48_000, 2))),
            )
        }

        fn album_with(
            name: &str,
            tracks: &[(&str, u32, u32)],
            sink: player::SinkFactory,
        ) -> (App, Arc<Events>, i64) {
            use std::os::fd::AsRawFd;
            let config = dirs(name);
            let root = PathBuf::from(&config.library_dir).join("music");
            std::fs::create_dir_all(root.join("Band/2020 - Record")).unwrap();
            let app = App::new(config).unwrap();
            app.add_folder(MusicFolder {
                doc_id: "f".into(),
                tree_uri: "content://t".into(),
            })
            .unwrap();
            let entries: Vec<ScanEntry> = tracks
                .iter()
                .map(|(t, rate, ms)| {
                    let rel = format!("Band/2020 - Record/{t}.wav");
                    write_wav(&root.join(&rel), *rate, *ms);
                    ScanEntry {
                        doc_id: rel.clone(),
                        rel_path: rel,
                        size: 1,
                        mtime_ms: 1,
                    }
                })
                .collect();
            let listing: Vec<ScanEntry> = entries
                .iter()
                .map(|e| ScanEntry {
                    rel_path: e.rel_path.clone(),
                    size: e.size,
                    mtime_ms: e.mtime_ms,
                    // A track whose name says so can't be opened.
                    doc_id: if e.rel_path.contains("broken") {
                        format!("bad{}", e.doc_id)
                    } else {
                        e.doc_id.clone()
                    },
                })
                .collect();
            app.plan_scan("f", listing).unwrap();
            for e in entries {
                let file = File::open(root.join(&e.doc_id)).unwrap();
                assert!(app.scan_file("f", e, file.as_raw_fd()).unwrap());
            }
            app.regroup().unwrap();
            let id = app.albums(AlbumSort::Title, true).unwrap()[0].albums[0].id;
            let events = Arc::new(Events::default());
            app.start_player_with(
                Arc::clone(&events) as Arc<dyn PlayerEvents>,
                Arc::new(Opener(root)),
                sink,
            )
            .unwrap();
            (app, events, id)
        }

        /// Waits for the player's state to satisfy `f`.
        fn wait(app: &App, what: &str, f: impl Fn(&PlayerState) -> bool) -> PlayerState {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                let s = app.player_state().unwrap();
                if f(&s) {
                    return s;
                }
                assert!(Instant::now() < until, "waited for {what}: {s:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Tags fixture file `name` in `root` as a tagger would, and scans it again.
        fn tag(app: &App, root: &Path, name: &str) {
            use std::os::fd::AsRawFd;
            let path = root.join(name);
            let mut f = File::options().read(true).write(true).open(&path).unwrap();
            let fields = [
                ("TITLE", name),
                ("ARTIST", "Band"),
                ("ALBUMARTIST", "Band"),
                ("ALBUM", "Record"),
            ]
            .map(|(k, v)| (k.to_owned(), vec![v.to_owned()]));
            groovist_core::write::write(&mut f, &fields, None, &root.join("tagger.spare"), "t")
                .unwrap();
            let rel = format!("Band/2020 - Record/{name}");
            let entry = ScanEntry {
                doc_id: rel.clone(),
                rel_path: rel,
                size: 2,
                mtime_ms: 2,
            };
            let file = File::open(&path).unwrap();
            assert!(app.scan_file("f", entry, file.as_raw_fd()).unwrap());
            app.regroup().unwrap();
        }

        fn album_root(name: &str) -> PathBuf {
            std::env::temp_dir()
                .join(format!("groovist-ffi-{name}-{}", std::process::id()))
                .join("no_backup/music/Band/2020 - Record")
        }

        /// Field `field` of `file` as a scan reads it.
        fn file_tag(file: &Path, field: &str) -> Vec<String> {
            groovist_core::scan::read(File::open(file).unwrap())
                .unwrap()
                .tags
                .into_iter()
                .filter(|(f, _)| f == field)
                .map(|(_, v)| v)
                .collect()
        }

        fn album_source(app: &App, track: i64) -> edit::TagSource {
            app.track_tags(track)
                .unwrap()
                .unwrap()
                .into_iter()
                .find(|t| t.field == "ALBUM")
                .unwrap()
                .source
        }

        #[test]
        fn a_fix_tags_files_named_by_their_paths() {
            use crate::net::tests::{all_on, fake, ok};
            let (app, _events, id) = album(
                "fix-writes",
                &[("01 One", 48_000, 100), ("02 Two", 48_000, 100)],
            );
            let root = album_root("fix-writes");
            assert_eq!(
                file_tag(&root.join("01 One.wav"), "ALBUM"),
                Vec::<String>::new(),
                "untagged"
            );
            app.set_fetcher(fake(vec![ok(&crate::fix::tests::release(
                "r1",
                [100, 100],
            ))]));
            all_on(&app, "");
            app.set_write_files(true).unwrap();
            let w = app.fix_album(id, "r1".into(), false).unwrap().unwrap();
            assert_eq!(w.failed, 0, "{w:?}");
            for (name, title) in [("01 One.wav", "One"), ("02 Two.wav", "Two")] {
                let file = root.join(name);
                assert_eq!(file_tag(&file, "ALBUM"), ["Hits!"], "{name}");
                assert_eq!(file_tag(&file, "TITLE"), [title], "{name}");
                assert_eq!(file_tag(&file, "ALBUMARTIST"), ["Band"], "{name}");
                assert_eq!(file_tag(&file, "MUSICBRAINZ_ALBUMID"), ["r1"], "{name}");
            }
            assert_eq!(app.album_page(id).unwrap().unwrap().title, "Hits!");
        }

        #[test]
        fn a_cover_edit_is_written_and_reverted() {
            let (app, _events, id) = album("cover-writes", &[("01 One", 48_000, 100)]);
            let root = album_root("cover-writes");
            tag(&app, &root, "01 One.wav");
            let file = root.join("01 One.wav");
            let front = |file: &Path| {
                let mut f = File::open(file).unwrap();
                groovist_core::write::front_cover(&mut f).unwrap()
            };
            // A front cover groovist can't show, nor lofty tell the format of (WebP).
            let gif = b"RIFF\x04\x00\x00\x00WEBP".to_vec();
            {
                use std::os::fd::AsRawFd;
                let mut f = File::options().read(true).write(true).open(&file).unwrap();
                groovist_core::write::write(
                    &mut f,
                    &[],
                    Some(Some((&gif, Some("image/webp")))),
                    &root.join("gif.spare"),
                    "t",
                )
                .unwrap();
                let rel = "Band/2020 - Record/01 One.wav".to_owned();
                let entry = ScanEntry {
                    doc_id: rel.clone(),
                    rel_path: rel,
                    size: 3,
                    mtime_ms: 3,
                };
                assert!(
                    app.scan_file("f", entry, File::open(&file).unwrap().as_raw_fd())
                        .unwrap()
                );
                app.regroup().unwrap();
            }
            assert_eq!(app.album_page(id).unwrap().unwrap().cover_path, None);
            let image = std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/cover.png"),
            )
            .unwrap();
            let name = app.db().keep_cover_image(&image, None).unwrap();
            app.set_write_files(true).unwrap();
            let w = app.edit_album(id, "~COVER", vec![name.clone()]).unwrap();
            assert_eq!(w.failed, 0, "{w:?}");
            assert_eq!(front(&file).as_deref(), Some(&image[..]));
            let shown = app.album_page(id).unwrap().unwrap().cover_path;
            assert!(
                shown.is_some_and(|p| p.contains(&name)),
                "the album shows it"
            );
            // Reverted: the file's own front cover is back, though groovist couldn't show it.
            assert_eq!(
                app.revert_album(id, Some("~COVER".into())).unwrap().failed,
                0
            );
            assert_eq!(front(&file), Some(gif));
            assert_eq!(app.album_page(id).unwrap().unwrap().cover_path, None);
            assert_eq!(
                app.db().cover_image(&name).unwrap(),
                None,
                "no edit names it"
            );
        }

        #[test]
        fn edits_are_written_to_the_files_and_reverts_put_them_back() {
            let (app, _events, id) = album(
                "writes",
                &[("01 One", 48_000, 100), ("02 broken", 48_000, 100)],
            );
            let root = album_root("writes");
            tag(&app, &root, "01 One.wav");
            tag(&app, &root, "02 broken.wav");
            let one = app.album_page(id).unwrap().unwrap().tracks[0].id;
            let none = edit::FileWrites {
                failed: 0,
                reason: None,
            };

            // Off by default: the library only.
            assert!(!app.write_files().unwrap());
            assert_eq!(
                app.edit_track(one, "GENRE", vec!["Jazz".into()]).unwrap(),
                none
            );
            assert_eq!(
                file_tag(&root.join("01 One.wav"), "GENRE"),
                Vec::<String>::new()
            );
            app.revert_track(one, None).unwrap();

            app.set_write_files(true).unwrap();
            let w = app
                .edit_album(id, "ALBUM", vec!["Record (Live)".into()])
                .unwrap();
            // The broken track can't be opened: its edit stays in the library.
            assert_eq!(
                w,
                edit::FileWrites {
                    failed: 1,
                    reason: Some(edit::WriteFailure::Access)
                }
            );
            assert_eq!(
                file_tag(&root.join("01 One.wav"), "ALBUM"),
                ["Record (Live)"]
            );
            // Nothing else in the file changed.
            assert_eq!(file_tag(&root.join("01 One.wav"), "TITLE"), ["01 One.wav"]);
            assert_eq!(app.album_page(id).unwrap().unwrap().title, "Record (Live)");
            assert_eq!(
                album_source(&app, one),
                edit::TagSource::Library {
                    file: vec!["Record".into()],
                    written: true
                }
            );

            // A revert puts the file back, even with writing off.
            app.set_write_files(false).unwrap();
            assert_eq!(app.revert_album(id, None).unwrap(), none);
            assert_eq!(file_tag(&root.join("01 One.wav"), "ALBUM"), ["Record"]);
            assert_eq!(app.album_page(id).unwrap().unwrap().title, "Record");
            assert_eq!(
                app.album_tags(id).unwrap().unwrap()[0].edited,
                0,
                "every edit gone"
            );
            assert!(!root.join("../../../write.spare").exists());
        }

        #[test]
        fn edits_that_cant_be_written_say_why_and_stay() {
            let (app, _events, id) = album(
                "unwritable",
                &[
                    ("01 One", 48_000, 100),
                    ("02 Two", 48_000, 100),
                    ("03 Three", 48_000, 100),
                ],
            );
            let root = album_root("unwritable");
            tag(&app, &root, "01 One.wav");
            tag(&app, &root, "02 Two.wav");
            let page = app.album_page(id).unwrap().unwrap();
            let by_title = |title: &str| page.tracks.iter().find(|t| t.title == title).unwrap().id;
            let (one, three) = (by_title("01 One.wav"), by_title("Three"));
            app.set_write_files(true).unwrap();
            let failed = |why| edit::FileWrites {
                failed: 1,
                reason: Some(why),
            };

            // A field WAV's ID3 tag has no frame for: kept in the library, and said why.
            let w = app
                .edit_track(one, "MOOD_OF_THE_DAY", vec!["calm".into()])
                .unwrap();
            assert_eq!(w, failed(edit::WriteFailure::Unsupported));
            // Its values come from its path: written alone, the field would hide the rest.
            let w = app.edit_track(three, "GENRE", vec!["Jazz".into()]).unwrap();
            assert_eq!(w, failed(edit::WriteFailure::Untagged));

            let path = root.join("01 One.wav");

            // A written edit whose file has gone stays: there's nothing to put back into.
            app.edit_track(one, "DATE", vec!["2021".into()]).unwrap();
            let moved = root.join("01 One.moved");
            std::fs::rename(&path, &moved).unwrap();
            let w = app.revert_track(one, Some("DATE".into())).unwrap();
            assert_eq!(w, failed(edit::WriteFailure::Access));
            std::fs::rename(&moved, &path).unwrap();
            app.revert_track(one, None).unwrap();

            // Written while playing: the player pauses and lets go of its files, then
            // plays on where it was.
            let cmd = app.play_album(id, Some(one));
            wait(&app, "loaded", |s| {
                s.last_command >= cmd && s.index.is_some()
            });
            let cmd = app.play();
            wait(&app, "playing", |s| {
                s.last_command >= cmd && s.state == player::PlaybackState::Playing
            });
            let w = app.edit_album(id, "DATE", vec!["2022".into()]).unwrap();
            assert_eq!(
                w,
                failed(edit::WriteFailure::Untagged),
                "only the untagged one"
            );
            assert_eq!(file_tag(&path, "DATE"), ["2022"]);
            wait(&app, "playing again", |s| {
                s.state == player::PlaybackState::Playing
            });
        }

        #[test]
        fn a_file_a_write_left_broken_is_put_back() {
            let (app, _events, _) = album("recovery", &[("01 One", 48_000, 100)]);
            let root = album_root("recovery");
            let path = root.join("01 One.wav");
            let before = std::fs::read(&path).unwrap();
            let spare = app.spare.lock().unwrap().clone();
            std::fs::write(&spare, &before).unwrap();
            let mut record = spare.as_os_str().to_owned();
            record.push(".of");
            std::fs::write(&record, "f\nBand/2020 - Record/01 One.wav").unwrap();
            std::fs::write(&path, b"broken").unwrap();
            let opener = app.opener.lock().unwrap().clone().unwrap();
            edit::recover(&spare, &*opener).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert!(!spare.exists());
        }

        #[test]
        fn library_health_merges_split_discs() {
            let (app, _events, _) = album("health", &[("01 One", 48_000, 100)]);
            let store = |path: &str, title: &str| {
                let track = groovist_core::scan::Track {
                    codec: "flac".into(),
                    duration_ms: 1000,
                    sample_rate: Some(44_100),
                    bit_depth: Some(16),
                    channels: Some(2),
                    bitrate: None,
                    tags: [
                        ("ALBUM", "Double"),
                        ("ARTIST", "Duo"),
                        ("TITLE", title),
                        ("TRACKNUMBER", "1"),
                    ]
                    .map(|(f, v)| (f.to_owned(), v.to_owned()))
                    .to_vec(),
                    content_hash: path.bytes().collect(),
                    picture: None,
                    cover: None,
                };
                let entry = groovist_core::scan::Entry {
                    rel_path: path.into(),
                    size: 1,
                    mtime_ms: 1,
                };
                app.db().store_track("f", &entry, &track).unwrap();
            };
            store("Double/CD1/1.flac", "x");
            store("Double/CD2/1.flac", "y");
            app.regroup().unwrap();
            let h = app.library_health().unwrap();
            assert_eq!(h.split_discs.len(), 1);
            let ids: Vec<i64> = h.split_discs[0].albums.iter().map(|a| a.id).collect();
            let shown = health::Merge::Discs { count: 2 };
            assert_eq!(h.split_discs[0].merge, shown);
            // A plan other than the one now: nothing happens.
            let other = health::Merge::AlbumArtist { name: "Duo".into() };
            assert_eq!(app.merge_albums(ids.clone(), other.clone()).unwrap(), None);
            let w = app.merge_albums(ids, shown).unwrap().unwrap();
            assert_eq!(w.failed, 0);
            let h = app.library_health().unwrap();
            assert_eq!(h.split_discs, []);
            let doubles: Vec<AlbumTile> = app
                .albums(AlbumSort::Title, true)
                .unwrap()
                .into_iter()
                .flat_map(|s| s.albums)
                .filter(|a| a.title == "Double")
                .collect();
            assert_eq!(doubles.len(), 1, "one album");
            assert_eq!(doubles[0].track_count, 2);
            assert!(h.no_year.iter().any(|a| a.title == "Double"));
            assert_eq!(app.merge_albums(vec![], other).unwrap(), None);
        }

        #[test]
        fn the_queue_screens_view() {
            let (app, _events, album) = album(
                "queue view",
                &[("01 - One", 44_100, 300), ("02 - Two", 44_100, 300)],
            );
            assert_eq!(app.queue_view().unwrap().blocks, []);
            app.play_album(album, Some(-1));
            let cmd = app.add_to_queue(vec![album]);
            let s = wait(&app, "queued", |s| s.last_command >= cmd);
            let v = app.queue_view().unwrap();
            assert_eq!(v.version, s.queue_version);
            assert_eq!(v.blocks.len(), 2);
            let b = &v.blocks[0];
            assert_eq!(
                (
                    b.album_id,
                    b.title.as_str(),
                    b.artist.as_str(),
                    b.track_count
                ),
                (Some(album), "Record", "Band", 2)
            );
            // The current block expanded, on its first track.
            let titles: Vec<&str> = v.tracks.iter().map(|t| t.track.title.as_str()).collect();
            assert_eq!((titles, v.current), (vec!["One", "Two"], Some(0)));
            let cmd = app.remove_blocks(vec![v.blocks[1].id]);
            let s = wait(&app, "removed", |s| s.last_command >= cmd);
            let after = app.queue_view().unwrap();
            assert_eq!((after.blocks.len(), after.version), (1, s.queue_version));
            assert!(after.version > v.version);
            let cmd = app.move_blocks_next(vec![]);
            wait(&app, "moved", |s| s.last_command >= cmd);
            assert_eq!(app.queue_view().unwrap().blocks.len(), 1);
            // A song shuffle's block: no album, the whole library.
            let cmd = app.shuffle_songs(None);
            wait(&app, "shuffled", |s| s.last_command >= cmd);
            let v = app.queue_view().unwrap();
            assert_eq!(
                (
                    v.blocks[0].album_id,
                    v.blocks[0].title.as_str(),
                    v.blocks[0].track_count
                ),
                (None, "", 2)
            );
        }

        #[test]
        fn a_song_alone_through_the_app() {
            let (app, _events, album) = album(
                "song",
                &[("01 - One", 44_100, 300), ("02 - Two", 44_100, 300)],
            );
            let track = app.album_page(album).unwrap().unwrap().tracks[1].id;
            app.play_track(track);
            app.add_track_to_queue(track);
            let cmd = app.play_track_next(track);
            wait(&app, "queued", |s| s.last_command >= cmd);
            let v = app.queue_view().unwrap();
            let b = &v.blocks[0];
            assert_eq!(
                (
                    b.kind,
                    b.album_id,
                    b.title.as_str(),
                    b.artist.as_str(),
                    b.track_count
                ),
                (QueueBlockKind::Track, None, "Two", "Band", 1)
            );
            assert_eq!(v.blocks.len(), 3);
        }

        #[test]
        fn playlists_through_the_app() {
            let (app, _events, album) = album(
                "playlists",
                &[("01 - One", 44_100, 300), ("02 - Two", 44_100, 300)],
            );
            let track = app.album_page(album).unwrap().unwrap().tracks[1].id;
            let p = app.create_playlist("road").unwrap();
            let added = app
                .add_to_playlist(
                    p,
                    vec![
                        PlaylistItem::Track { id: track },
                        PlaylistItem::Album { id: album },
                    ],
                )
                .unwrap();
            assert_eq!(added, 2);
            let file =
                std::env::temp_dir().join(format!("groovist-ffi-export-{}.db", std::process::id()));
            let _ = std::fs::remove_file(&file);
            // Exported, changed, imported: as exported, the playlist under a new id.
            let gain = |mode| ReplayGain { mode, preamp_db: 0 };
            app.set_replaygain(gain(ReplayGainMode::Album)).unwrap();
            app.export_userdata(file.to_str().unwrap()).unwrap();
            app.set_replaygain(gain(ReplayGainMode::Off)).unwrap();
            app.import_userdata(file.to_str().unwrap()).unwrap();
            assert_eq!(app.replaygain().unwrap(), gain(ReplayGainMode::Album));
            std::fs::remove_file(&file).unwrap();
            assert!(matches!(
                app.import_userdata(file.to_str().unwrap()),
                Err(AppError::Db(_))
            ));
            std::fs::write(&file, "text, not a database, long enough to fill a header").unwrap();
            assert!(matches!(
                app.import_userdata(file.to_str().unwrap()),
                Err(AppError::NotAnExport)
            ));
            std::fs::remove_file(&file).unwrap();
            let p = app.playlists().unwrap()[0].id;
            let report = app.rematch().unwrap();
            assert_eq!(
                (report.entries, report.matched_entries, report.missing),
                (2, 2, vec![])
            );
            app.rename_playlist(p, "trip").unwrap();
            let rows = app.playlists().unwrap();
            assert_eq!(
                (
                    rows[0].name.as_str(),
                    rows[0].items,
                    rows[0].duration_ms,
                    rows[0].cover_paths.len()
                ),
                ("trip", 2, 900, 0)
            );
            let page = app.playlist_page(p).unwrap().unwrap();
            let e: Vec<(bool, &str)> = page
                .entries
                .iter()
                .map(|e| (e.is_album, e.title.as_str()))
                .collect();
            assert_eq!(e, [(false, "Two"), (true, "Record")]);
            assert!(app.playlist_page(-1).unwrap().is_none());
            let ids: Vec<i64> = page.entries.iter().map(|e| e.id).collect();
            app.move_playlist_entries(p, vec![ids[1]], true).unwrap();
            assert_eq!(app.playlist_page(p).unwrap().unwrap().entries[0].id, ids[1]);
            // Played, labelled with its name; put next (after the playing entry), added, shuffled.
            app.play_playlist(p, None);
            let cmd = app.play_playlist_next(p);
            let cmd = cmd.max(app.add_playlist_to_queue(p));
            wait(&app, "queued", |s| s.last_command >= cmd);
            let v = app.queue_view().unwrap();
            let counts: Vec<u32> = v.blocks.iter().map(|b| b.track_count).collect();
            assert_eq!(counts, [2, 3, 1, 3]);
            let last = (v.blocks[3].kind, v.blocks[3].title.as_str());
            assert_eq!(last, (QueueBlockKind::Playlist, "trip"));
            let cmd = app.shuffle_playlist_albums(p);
            wait(&app, "shuffled", |s| s.last_command >= cmd);
            assert_eq!(
                app.queue_view().unwrap().blocks[0].kind,
                QueueBlockKind::Playlist
            );
            let cmd = app.shuffle_playlist_songs(p);
            wait(&app, "shuffled songs", |s| s.last_command >= cmd);
            let v = app.queue_view().unwrap();
            assert_eq!(
                (
                    v.blocks[0].kind,
                    v.blocks[0].title.as_str(),
                    v.blocks[0].track_count
                ),
                (QueueBlockKind::Shuffle, "trip", 2)
            );
            // Removed and deleted; a queued playlist that's deleted keeps no name.
            let cmd = app.play_playlist(p, Some(ids[1]));
            wait(&app, "played", |s| s.last_command >= cmd);
            app.remove_playlist_entries(p, vec![ids[0]]).unwrap();
            app.delete_playlist(p).unwrap();
            let cmd = app.next_album();
            wait(&app, "settled", |s| s.last_command >= cmd);
            assert_eq!(app.queue_view().unwrap().blocks[0].title, "");
            assert_eq!(app.playlists().unwrap(), []);
        }

        #[test]
        fn details_and_the_signal_path() {
            let (app, _events, album) = album(
                "details",
                &[("01 - One", 44_100, 2000), ("02 - Two", 96_000, 300)],
            );
            app.play_album(album, None);
            app.play();
            // Reported once heard, at the track's own rate.
            let s = wait(&app, "a stream", |s| s.stream.is_some());
            let stream = s.stream.unwrap();
            assert_eq!(
                (
                    stream.decoded_rate,
                    stream.decoded_channels,
                    stream.output_rate
                ),
                (44_100, 2, 44_100)
            );
            // The null output names no device and no sharing mode.
            assert_eq!((stream.device_id, stream.mixed), (None, None));
            let one = s.queue[0].track.id;
            let path = app.signal_path(one, stream, None).unwrap().unwrap();
            assert_eq!(path.file.codec.as_deref(), Some("pcm"));
            assert_eq!(path.file.bit_depth, Some(16));
            assert_eq!(path.app_resampled_to, None);
            assert_eq!(path.android_rate, AndroidRate::Unknown);
            // A device that refused 44.1 kHz: the app resampled to 48.
            let resampled = StreamInfo {
                output_rate: 48_000,
                ..stream
            };
            let path = app.signal_path(one, resampled, None).unwrap().unwrap();
            assert_eq!(path.app_resampled_to, Some(48_000));
            assert_eq!(app.signal_path(-1, stream, None).unwrap(), None);

            let d = app.track_details(one).unwrap().unwrap();
            assert_eq!(d.title, "One");
            assert_eq!(d.container.as_deref(), Some("wav"));
            assert_eq!(d.lossless, Some(true));
            assert_eq!(d.path, "Band/2020 - Record/01 - One.wav");
            assert_eq!(app.track_details(-1).unwrap(), None);

            let f = app.album_formats(album).unwrap().unwrap();
            assert_eq!(f.common.sample_rate, Some(44_100));
            assert_eq!(f.common_count, 1);
            assert_eq!(
                f.tracks.iter().map(|t| t.differs).collect::<Vec<_>>(),
                [false, true]
            );
            assert_eq!(app.album_formats(-1).unwrap(), None);
        }

        #[test]
        fn plays_an_album_through_across_rates() {
            let (app, events, album) = album(
                "play-through",
                &[
                    ("01 - One", 44_100, 300),
                    ("02 - Two", 48_000, 300),
                    ("03 - Three", 96_000, 300),
                ],
            );
            let cmd = app.play_album(album, None);
            app.play();
            let s = wait(&app, "the album", |s| s.last_command >= cmd);
            assert_eq!(s.queue.len(), 3);
            assert_eq!(
                s.queue
                    .iter()
                    .map(|q| q.track.title.as_str())
                    .collect::<Vec<_>>(),
                ["One", "Two", "Three"]
            );
            assert_eq!(s.queue[0].track.album, "Record");
            assert_eq!(s.queue[0].track.album_artist, "Band");
            assert_eq!(s.queue[0].track.artist, "Band");
            assert_eq!(s.index, Some(0));
            let end = wait(&app, "the end", |s| s.state == PlaybackState::Ended);
            assert_eq!(end.index, Some(2));
            // Every track was heard, in order.
            let heard: Vec<u32> = {
                let states = events.states.lock().unwrap();
                let mut v: Vec<u32> = states.iter().filter_map(|s| s.index).collect();
                v.dedup();
                v
            };
            assert_eq!(heard, [0, 1, 2]);
            assert_eq!(events.errors.lock().unwrap().len(), 0);
            assert_eq!(end.duration_ms, Some(300));
        }

        #[test]
        fn next_previous_and_skip_to() {
            let (app, _events, album) = album(
                "controls",
                &[
                    ("01 - A", 44_100, 8000),
                    ("02 - B", 44_100, 8000),
                    ("03 - C", 44_100, 8000),
                ],
            );
            let second = app.album_page(album).unwrap().unwrap().tracks[1].id;
            let cmd = app.play_album(album, Some(second));
            let s = wait(&app, "loaded", |s| s.last_command >= cmd);
            assert_eq!(s.index, Some(1));
            assert_eq!(s.state, PlaybackState::Paused);
            let cmd = app.next_track();
            assert_eq!(wait(&app, "next", |s| s.last_command >= cmd).index, Some(2));
            // At the last track there's no next.
            let cmd = app.next_track();
            assert_eq!(
                wait(&app, "no next", |s| s.last_command >= cmd).index,
                Some(2)
            );
            // Early in a track: the one before.
            let cmd = app.previous_track();
            assert_eq!(
                wait(&app, "previous", |s| s.last_command >= cmd).index,
                Some(1)
            );
            let block = s.queue[0].block;
            let cmd = app.skip_to(block, 0);
            assert_eq!(
                wait(&app, "skip to", |s| s.last_command >= cmd).index,
                Some(0)
            );
            // The first track's previous is its start.
            let cmd = app.previous_track();
            assert_eq!(
                wait(&app, "restart", |s| s.last_command >= cmd).index,
                Some(0)
            );
            let cmd = app.skip_to(block, 7);
            assert_eq!(
                wait(&app, "no such", |s| s.last_command >= cmd).index,
                Some(0)
            );
            // Some seconds in: previous restarts it.
            let cmd = app.seek_to(5000);
            wait(&app, "seek", |s| {
                s.last_command >= cmd && s.position_ms == Some(5000)
            });
            app.play();
            wait(&app, "playing", |s| s.state == PlaybackState::Playing);
            let cmd = app.previous_track();
            let s = wait(&app, "back to the start", |s| {
                s.last_command >= cmd && s.position_ms.is_some_and(|p| p < 3000)
            });
            assert_eq!(s.index, Some(0));
            app.pause();
            wait(&app, "paused", |s| s.state == PlaybackState::Paused);
        }

        #[test]
        fn waveforms_are_decoded_once_and_kept() {
            let (app, _, album) = album(
                "wave",
                &[("01 - Tone", 44_100, 500), ("02 - broken", 44_100, 200)],
            );
            let tracks = app.album_page(album).unwrap().unwrap().tracks;
            let w = app.waveform(tracks[0].id, 50).unwrap();
            assert_eq!(w.len(), 50);
            // A steady tone: as loud all through.
            assert!(w.iter().all(|&p| (p - 1.0).abs() < 0.01), "{w:?}");
            // Kept: the same again, even with its file gone.
            let file = std::env::temp_dir()
                .join(format!("groovist-ffi-wave-{}", std::process::id()))
                .join("no_backup/music/Band/2020 - Record/01 - Tone.wav");
            std::fs::remove_file(file).unwrap();
            assert_eq!(app.waveform(tracks[0].id, 50).unwrap(), w);
            // Any other zoom from the same decode, with the file still gone.
            assert_eq!(app.waveform(tracks[0].id, 200).unwrap().len(), 200);
            assert!(app.waveform(tracks[1].id, 50).is_err());
            assert!(app.waveform(9999, 50).is_err());
        }

        #[test]
        fn a_waveform_needs_the_player() {
            let app = App::new(dirs("wave-early")).unwrap();
            assert!(app.waveform(1, 10).is_err());
        }

        #[test]
        fn a_track_that_wont_open_is_reported_and_skipped() {
            let (app, events, album) = album(
                "broken",
                &[
                    ("01 - Fine", 44_100, 200),
                    ("02 - broken", 44_100, 200),
                    ("03 - Last", 44_100, 200),
                ],
            );
            let cmd = app.play_album(album, None);
            app.play();
            wait(&app, "loaded", |s| s.last_command >= cmd);
            let end = wait(&app, "the end", |s| s.state == PlaybackState::Ended);
            assert_eq!(end.index, Some(2));
            let errors = events.errors.lock().unwrap().clone();
            assert_eq!(errors, ["broken: can't open the file"]);
            // Starting on it: the next one plays instead.
            let broken = app.album_page(album).unwrap().unwrap().tracks[1].id;
            let cmd = app.play_album(album, Some(broken));
            assert_eq!(
                wait(&app, "skipped", |s| s.last_command >= cmd).index,
                Some(2)
            );
            // An album that's gone: reported, nothing changes.
            let cmd = app.play_album(9999, None);
            assert_eq!(wait(&app, "gone", |s| s.last_command >= cmd).index, Some(2));
            assert!(
                events
                    .errors
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .contains("gone")
            );
        }

        /// A device that won't open.
        struct NoDevice;

        impl tonearm::sink::Sink for NoDevice {
            fn open(
                &mut self,
                _: tonearm::sink::SinkConfig,
            ) -> Result<tonearm::sink::SinkInfo, tonearm::sink::SinkError> {
                Err(tonearm::sink::SinkError::NoDevice)
            }
            fn start(
                &mut self,
                _: Box<dyn tonearm::sink::RenderFn>,
            ) -> Result<(), tonearm::sink::SinkError> {
                Err(tonearm::sink::SinkError::NoDevice)
            }
            fn stop(&mut self) -> Result<(), tonearm::sink::SinkError> {
                Ok(())
            }
            fn presented_frames(&self) -> Option<(u64, Instant)> {
                None
            }
            fn session_id(&self) -> Option<i32> {
                None
            }
        }

        #[test]
        fn no_audio_output_is_reported() {
            let (app, events, album) = album_with(
                "no-device",
                &[("01 - A", 44_100, 200)],
                Box::new(|| Box::new(NoDevice)),
            );
            // A second start keeps the first player.
            app.start_player(
                Arc::clone(&events) as Arc<dyn PlayerEvents>,
                Arc::new(Opener(PathBuf::new())),
            )
            .unwrap();
            let cmd = app.play_album(album, None);
            app.play();
            let s = wait(&app, "tried", |s| s.last_command > cmd);
            assert_eq!(s.state, PlaybackState::Idle);
            let errors = events.errors.lock().unwrap().clone();
            assert_eq!(errors.len(), 1);
            assert!(errors[0].starts_with("audio output"), "{errors:?}");
        }

        #[test]
        fn without_the_player_nothing_happens() {
            let app = App::new(dirs("no-player")).unwrap();
            assert_eq!(app.player_state(), None);
            assert_eq!(app.play_album(1, None), 0);
            assert_eq!(app.play(), 0);
            assert_eq!(app.pause(), 0);
            assert_eq!(app.seek_to(1), 0);
            assert_eq!(app.next_track(), 0);
            assert_eq!(app.previous_track(), 0);
            assert_eq!(app.skip_to(1, 0), 0);
            assert_eq!(app.play_albums(vec![1]), 0);
            assert_eq!(app.play_next(vec![1]), 0);
            assert_eq!(app.add_to_queue(vec![1]), 0);
            assert_eq!(app.shuffle_songs(None), 0);
            assert_eq!(app.shuffle_albums(Some(1)), 0);
            assert_eq!(app.next_album(), 0);
            // A regroup with no player: nothing to tell.
            app.regroup().unwrap();
        }
    }
}
