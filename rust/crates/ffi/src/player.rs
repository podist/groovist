// SPDX-License-Identifier: MIT
//! Playback: tonearm's engine behind a control thread, playing the block queue (PLY-1 to
//! PLY-5, QUE-1 to QUE-9, PLY-11).
//!
//! The thread owns the engine and the queue. Calls from Kotlin only queue a command and read
//! the last published state, so they never block the caller (often the main thread) on a
//! stream open or a file open. The engine is made on the first track loaded, so `App` works
//! without an audio device. Each track plays at its own sample rate (the stream reopens
//! between tracks whose rates differ), decoded in the app, and the track after the one
//! playing (into the next block at a block's end) is always queued in the engine so it
//! follows without a gap.
//!
//! The queue is saved as it changes and restored, paused, when the player starts, once the
//! library has tracks (after a backup restore, once it's rescanned).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use groovist_core::queue::{Block, BlockKind, NewBlock, Part, Pos, Queue, View};
use tonearm::decode::Decoder;
use tonearm::engine::{Engine, EngineConfig, EngineEvent, State, Status};
use tonearm::pipeline::Item;
use tonearm::sink::{ContentType, Sink, SinkConfig};

/// Ticks: ~4 Hz while playing or buffering, 1 Hz otherwise (the engine's housekeeping still
/// needs them).
const TICK_ACTIVE: Duration = Duration::from_millis(250);
const TICK_IDLE: Duration = Duration::from_secs(1);

/// `previous` past this far into a track goes back to its start, not to the track before.
const RESTART_AFTER_MS: u64 = 3000;

/// How often the position is saved while playing (PLY-11).
const SAVE_EVERY: Duration = Duration::from_secs(10);

/// The published window of the queue: this many tracks of the current block before the
/// current one, and this many after it (on into the next blocks).
const WINDOW_BEFORE: usize = 25;
const WINDOW_AFTER: usize = 75;

/// Track details kept for the window; cleared when they'd grow past this.
const INFO_CACHE: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackState {
    /// Nothing loaded.
    Idle,
    Playing,
    Paused,
    /// Wants to play but has no audio yet.
    Buffering,
    /// The queue played to its end.
    Ended,
}

impl From<State> for PlaybackState {
    fn from(s: State) -> Self {
        match s {
            State::Idle => Self::Idle,
            State::Playing => Self::Playing,
            State::Paused => Self::Paused,
            State::Buffering => Self::Buffering,
            State::Ended => Self::Ended,
        }
    }
}

/// A queued track, as the notification and lock screen show it (SYS-1).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueTrack {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: i64,
    /// The album's artist ("Various Artists" for a compilation).
    pub album_artist: String,
    /// From the library, until the track opens.
    pub duration_ms: u64,
    pub cover_path: Option<String>,
}

/// A track's place in the queue, and the track.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueItem {
    /// Its block's id (unique in the queue).
    pub block: u64,
    /// Its index in the block.
    pub index: u32,
    pub track: QueueTrack,
}

/// What Kotlin shows and hands to Media3.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlayerState {
    pub state: PlaybackState,
    /// A window of the queue in play order: a few tracks of the current block before the
    /// current one, and those after it, on into the next blocks. Empty with nothing queued.
    pub queue: Vec<QueueItem>,
    /// The current track's index in `queue`: heard, or loaded and about to be.
    pub index: Option<u32>,
    /// Goes up whenever the queue changes (blocks or the current track): the queue screen
    /// refetches it ([`Player::queue`]).
    pub queue_version: u64,
    /// How many tracks the current block has: now playing's "track N of M", N being the
    /// current item's `index` + 1.
    pub block_tracks: Option<u32>,
    pub position_ms: Option<u64>,
    /// As decoded (encoder delay and padding trimmed); the library's until it opens.
    pub duration_ms: Option<u64>,
    /// The audio session, for the system equalizer (PLY-7); `None` before the first
    /// playback and on the host.
    pub audio_session_id: Option<i32>,
    /// The number of the last control call handled (each returns its number): this state
    /// already reflects it.
    pub last_command: u64,
    /// Times playback ran dry while audio was still to come (a late decoder).
    pub underruns: u64,
    /// Times the device ran dry because the audio callback came late.
    pub xruns: u64,
    /// The playing track's way to the output, for the signal path (DET-4); `None` before
    /// the output has opened.
    pub stream: Option<StreamInfo>,
    /// Fine scrubbing's sound is on (PLY-12): playback is held, whatever `state` says.
    pub scrubbing: bool,
}

/// How the playing track reaches the output (DET-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct StreamInfo {
    /// The decoder's output: float samples at the file's rate.
    pub decoded_rate: u32,
    pub decoded_channels: u32,
    /// The stream Android was handed; at another rate than the decoded one, the app
    /// resamples (the device refused the file's).
    pub output_rate: u32,
    pub output_channels: u32,
    /// Android's id of the output device (an `AudioDeviceInfo`'s), if it says.
    pub device_id: Option<i32>,
    /// Whether Android mixes the stream with others (shared), if it says.
    pub mixed: Option<bool>,
}

/// Android's outputs changed: devices that can carry music came or went (`AudioDeviceInfo`
/// ids), and where Android routes music now, where it says (Android 13 and later).
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct OutputChange {
    pub added: Vec<i32>,
    pub removed: Vec<i32>,
    pub routed: Option<Vec<i32>>,
}

impl OutputChange {
    /// Whether a stream on device `stream` (`None`: it doesn't say) is on the wrong device
    /// now. Android routes it to the new device on its own and on most versions reopens it
    /// there itself (tonearm then already has), but some move it without saying: reopening
    /// is what reports the new device. A reopen costs a gap, so only when needed.
    fn needs_reopen(&self, stream: Option<i32>) -> bool {
        let Some(stream) = stream else {
            return true;
        };
        if let Some(routed) = &self.routed {
            return !routed.contains(&stream);
        }
        // Without the route: a device that arrived takes it over unless the stream is already
        // on it; one that went matters only if it was the stream's.
        self.removed.contains(&stream) || (!self.added.is_empty() && !self.added.contains(&stream))
    }
}

impl PlayerState {
    const IDLE: Self = Self {
        state: PlaybackState::Idle,
        queue: Vec::new(),
        index: None,
        queue_version: 0,
        block_tracks: None,
        position_ms: None,
        duration_ms: None,
        audio_session_id: None,
        last_command: 0,
        underruns: 0,
        xruns: 0,
        stream: None,
        scrubbing: false,
    };
}

/// Callbacks into Kotlin. They arrive on a Rust thread: Kotlin hops to the main looper
/// before touching Media3 or the UI.
#[uniffi::export(with_foreign)]
pub trait PlayerEvents: Send + Sync {
    /// Right after every control call, ~4 Hz while playing or buffering, and on any change
    /// otherwise.
    fn player_state(&self, state: PlayerState);
    /// A track couldn't be played (it's skipped), or there's no audio output.
    fn playback_error(&self, message: String);
}

/// Which shuffle (QUE-5, QUE-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shuffle {
    Songs,
    Albums,
}

/// What `play next` and `add to queue` put in: albums, one block each, or a playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Albums(Vec<i64>),
    Playlist(i64),
    /// One song alone (from search).
    Track(i64),
}

/// What the player needs from the library and the saved queue. Called on the control
/// thread; an error is reported to Kotlin as a playback error.
pub trait Store: Send {
    /// One block per album of `ids`, each in track order.
    fn album_blocks(&self, ids: &[i64]) -> Result<Vec<NewBlock>, String>;
    /// A shuffle of `view`, drawn from `seed`.
    fn shuffle(&self, which: Shuffle, view: View, seed: u64) -> Result<Vec<NewBlock>, String>;
    /// Queued album block `block` (album `album`, queued with `tracks`) as the library has
    /// it now; `None` if it's gone.
    fn album_now(&self, block: u64, album: i64, tracks: &[i64])
    -> Result<Option<NewBlock>, String>;
    /// Playlist `id` as one block, its entries in order or shuffled from `seed`, only those
    /// in `part`; `None` if there's no such playlist.
    fn playlist_block(
        &self,
        id: i64,
        seed: Option<u64>,
        part: Part,
    ) -> Result<Option<NewBlock>, String>;
    /// Track `id` alone as a block; `None` if it's gone.
    fn track_block(&self, id: i64) -> Result<Option<NewBlock>, String>;
    /// Queued song block `block` (track `track` when queued) as the library has it now;
    /// `None` if it's gone.
    fn track_now(&self, block: u64, track: i64) -> Result<Option<NewBlock>, String>;
    /// Where entry `entry`'s tracks start in playlist `id`'s block; `None` if it's gone or
    /// missing.
    fn playlist_start(&self, id: i64, entry: i64) -> Result<Option<usize>, String>;
    /// Tracks `ids`' details; ones gone are left out.
    fn tracks(&self, ids: &[i64]) -> Result<Vec<QueueTrack>, String>;
    /// Opens track `id` for decoding, its ReplayGain as part of an album or not (PLY-6).
    fn open(&self, id: i64, in_album: bool) -> Result<Box<dyn Decoder>, String>;
    /// The saved queue and the position into its current track; `None` while the library
    /// has no tracks yet (not scanned, or rescanning after a backup restore).
    fn load(&self) -> Result<Option<(Queue, u64)>, String>;
    /// Saves the queue after its blocks changed.
    fn save(&self, queue: &Queue, position_ms: u64) -> Result<(), String>;
    /// Saves where playback is.
    fn save_position(&self, queue: &Queue, position_ms: u64) -> Result<(), String>;
}

pub type SinkFactory = Box<dyn Fn() -> Box<dyn Sink> + Send>;

/// Command number for the control thread's own messages: they answer no caller.
const INTERNAL: u64 = 0;

enum Command {
    /// Albums `albums`, one block each, replacing the current block: from track `track` of
    /// the first (its first if `None` or not on it).
    PlayAlbums {
        albums: Vec<i64>,
        track: Option<i64>,
    },
    /// Playlist `id`, replacing the current block (QUE-4), from entry `entry` (its start
    /// if `None`).
    PlayPlaylist {
        id: i64,
        entry: Option<i64>,
    },
    /// Track `id` alone, replacing the current block.
    PlayTrack(i64),
    PlayNext(Source),
    Add(Source),
    Shuffle(Shuffle, View),
    Play,
    Pause,
    SeekTo(u64),
    Next,
    Previous,
    NextAlbum,
    /// Track `index` of block `block`.
    SkipTo {
        block: u64,
        index: u32,
    },
    /// Fine scrubbing's sound (PLY-12): the track heard, opened again, follows the finger
    /// from `ms`; playback holds meanwhile.
    ScrubStart(u64),
    /// The finger is at `ms`.
    ScrubTo(u64),
    /// The finger let go: playback goes on from `ms` (where it let go; not if another track
    /// than the one dragged on is current by now), or where it was held.
    ScrubEnd(Option<u64>),
    /// Blocks out of the queue (the queue screen).
    Remove(Vec<u64>),
    /// Blocks right after the current one (the queue screen).
    MoveNext(Vec<u64>),
    /// The platform's outputs changed (a device plugged in or out): the stream reopens on
    /// the one routed to now, since some Android versions move it without saying (DET-4).
    OutputsChanged(OutputChange),
    /// The library changed (a scan or regroup finished).
    LibraryChanged,
    /// A playlist was edited: queued ones follow it.
    PlaylistsChanged,
    /// Files are about to be written (MET-3): pause, let go of every file, and keep later
    /// commands until [`Command::Unhold`]. Answered once done.
    Hold(std::sync::mpsc::Sender<()>),
    /// The files are written: play on if playback was playing, then the kept commands.
    Unhold,
    /// `Player` was dropped.
    Shutdown,
}

/// The handle `App` holds. Dropping it stops the control thread without waiting for it.
pub struct Player {
    /// The queue and the last number given out, under one lock so numbers follow queue order.
    commands: Mutex<(u64, Sender<(u64, Command)>)>,
    state: Arc<Mutex<PlayerState>>,
    queue: Arc<Mutex<Snapshot>>,
}

/// The queue as last published, and its [`PlayerState::queue_version`].
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub version: u64,
    pub queue: Queue,
}

impl Player {
    /// Starts the control thread, which restores the saved queue (paused) if the library is
    /// ready for it.
    ///
    /// # Errors
    /// If the thread can't be spawned.
    pub fn start(
        store: Box<dyn Store>,
        make_sink: SinkFactory,
        events: Arc<dyn PlayerEvents>,
    ) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(PlayerState::IDLE));
        let queue = Arc::new(Mutex::new(Snapshot::default()));
        let control = Control::new(
            store,
            make_sink,
            events,
            Arc::clone(&state),
            Arc::clone(&queue),
        );
        thread::Builder::new()
            .name("groovist-player".into())
            .spawn(move || control.run(&rx))?;
        Ok(Self {
            commands: Mutex::new((0, commands)),
            state,
            queue,
        })
    }

    /// Queues `command` and returns its number (see `PlayerState::last_command`).
    fn send(&self, command: Command) -> u64 {
        let mut guard = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        let (last, commands) = &mut *guard;
        *last += 1;
        // The thread only exits once this handle is gone.
        let _ = commands.send((*last, command));
        *last
    }

    /// Tap to play (QUE-1): albums `albums`, one block each, replace the current block, from
    /// track `track` of the first (its first if `None`). Playback state is unchanged:
    /// [`Player::play`] starts it.
    pub fn play_albums(&self, albums: Vec<i64>, track: Option<i64>) -> u64 {
        self.send(Command::PlayAlbums { albums, track })
    }

    /// `play` on a playlist (QUE-4): it replaces the current block, from entry `entry` (its
    /// start if `None`, or if the entry is gone or missing).
    pub fn play_playlist(&self, id: i64, entry: Option<i64>) -> u64 {
        self.send(Command::PlayPlaylist { id, entry })
    }

    /// `play` on a song alone: it replaces the current block.
    pub fn play_track(&self, id: i64) -> u64 {
        self.send(Command::PlayTrack(id))
    }

    /// `play next` (QUE-2): `source` right after the current block.
    pub fn play_next(&self, source: Source) -> u64 {
        self.send(Command::PlayNext(source))
    }

    /// `add to queue` (QUE-3): `source` at the end.
    pub fn add(&self, source: Source) -> u64 {
        self.send(Command::Add(source))
    }

    /// A shuffle of `view` replaces the whole queue (QUE-5, QUE-6).
    pub fn shuffle(&self, which: Shuffle, view: View) -> u64 {
        self.send(Command::Shuffle(which, view))
    }

    pub fn play(&self) -> u64 {
        self.send(Command::Play)
    }

    pub fn pause(&self) -> u64 {
        self.send(Command::Pause)
    }

    /// Pauses playback and closes every file it has open, before files are written
    /// (MET-3); later commands wait for [`Player::unhold`]. Returns once done, or false if
    /// the control thread didn't answer in time.
    pub fn hold(&self) -> bool {
        let (done, held) = std::sync::mpsc::channel();
        self.send(Command::Hold(done));
        held.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    /// Ends [`Player::hold`]: playback goes on where it was if it was playing.
    pub fn unhold(&self) -> u64 {
        self.send(Command::Unhold)
    }

    pub fn seek_to(&self, ms: u64) -> u64 {
        self.send(Command::SeekTo(ms))
    }

    /// Fine scrubbing's sound (PLY-12): the track heard follows the finger from `ms`, and
    /// playback holds until [`Player::seek_to`] (where the finger let go) or
    /// [`Player::scrub_end`].
    pub fn scrub_start(&self, ms: u64) -> u64 {
        self.send(Command::ScrubStart(ms))
    }

    /// The scrubbing finger is at `ms`.
    pub fn scrub_to(&self, ms: u64) -> u64 {
        self.send(Command::ScrubTo(ms))
    }

    /// Ends a drag: playback goes on from `at` (where the finger let go, if the track dragged
    /// on is still current), or where it was held.
    pub fn scrub_end(&self, at: Option<u64>) -> u64 {
        self.send(Command::ScrubEnd(at))
    }

    pub fn outputs_changed(&self, change: OutputChange) -> u64 {
        self.send(Command::OutputsChanged(change))
    }

    /// The next track, into the next block at a block's end; nothing at the last.
    pub fn next(&self) -> u64 {
        self.send(Command::Next)
    }

    /// The track before in the block, or this one's start if it has played a few seconds
    /// (or is the block's first).
    pub fn previous(&self) -> u64 {
        self.send(Command::Previous)
    }

    /// `next album` (QUE-9): the next block's start.
    pub fn next_album(&self) -> u64 {
        self.send(Command::NextAlbum)
    }

    /// Track `index` of block `block` (from [`PlayerState::queue`]); blocks before it leave
    /// the queue, as if played.
    pub fn skip_to(&self, block: u64, index: u32) -> u64 {
        self.send(Command::SkipTo { block, index })
    }

    /// The queue screen's `remove` (QUE-8): blocks `ids` leave the queue. The current one
    /// going, playback goes on from the start of the next.
    pub fn remove(&self, ids: Vec<u64>) -> u64 {
        self.send(Command::Remove(ids))
    }

    /// The queue screen's `play next` (QUE-8): blocks `ids` move right after the current
    /// one, in queue order.
    pub fn move_next(&self, ids: Vec<u64>) -> u64 {
        self.send(Command::MoveNext(ids))
    }

    /// The whole queue as last published, for the queue screen.
    pub fn queue(&self) -> Snapshot {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The library changed: queued albums follow it, and a queue not yet restored is.
    pub fn library_changed(&self) -> u64 {
        self.send(Command::LibraryChanged)
    }

    /// A playlist was edited: queued playlists follow it. A queue not yet restored waits
    /// for the library.
    pub fn playlists_changed(&self) -> u64 {
        self.send(Command::PlaylistsChanged)
    }

    /// The last published state.
    pub fn state(&self) -> PlayerState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let guard = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = guard.1.send((INTERNAL, Command::Shutdown));
    }
}

/// Calls into Kotlin. UniFFI turns an exception thrown by a callback into a panic; caught
/// here so a bug in a listener can't kill the player thread.
fn notify(callback: impl FnOnce()) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
}

/// The engine's key for an entry: unique per entry, minted by the control thread.
type Key = u64;

/// What an engine entry is: a queued track, opened.
struct Entry {
    pos: Pos,
    track: i64,
    /// Where it was loaded: its position until the engine reports one.
    start_ms: u64,
    duration_ms: Option<u64>,
    /// As decoded.
    format: tonearm::decode::Format,
}

/// The control thread's state.
struct Control {
    store: Box<dyn Store>,
    make_sink: SinkFactory,
    events: Arc<dyn PlayerEvents>,
    state: Arc<Mutex<PlayerState>>,
    snapshot: Arc<Mutex<Snapshot>>,
    last_sent: Option<PlayerState>,
    last_command: u64,
    engine: Option<Engine>,
    queue: Queue,
    /// Track details for the window, by id.
    info: HashMap<i64, QueueTrack>,
    /// Every entry the engine may still hold.
    entries: HashMap<Key, Entry>,
    next_key: Key,
    /// The engine's current entry as last seen, and the entry queued after it (or `None`:
    /// nothing follows).
    current: Option<Key>,
    queued: Option<(Key, Option<Key>)>,
    /// The queue's current track isn't in the engine (a restored queue): the position to
    /// load it at when playback starts.
    resume: Option<u64>,
    /// The saved queue hasn't been restored yet (the library had no tracks): it is once
    /// the library changes, unless something was queued meanwhile.
    restore_pending: bool,
    last_save: Instant,
    /// The queue entry the finger is dragging on, and its track (set at its start, sounding
    /// or not): the same song queued again is another entry.
    dragged: Option<(Pos, i64)>,
    /// When the state last went out (see [`TICK_SCRUB`]).
    last_publish: Instant,
    /// Playback was started and not paused since (the engine's state can't say: a paused
    /// stream that ran dry reads as buffering).
    wants_play: bool,
    /// Held while files are written: whether it was playing.
    held: Option<bool>,
    /// The commands that came while held, with their numbers.
    deferred: Vec<(u64, Command)>,
    /// Fine scrubbing's sound is on (PLY-12).
    scrubbing: bool,
}

impl Control {
    fn new(
        store: Box<dyn Store>,
        make_sink: SinkFactory,
        events: Arc<dyn PlayerEvents>,
        state: Arc<Mutex<PlayerState>>,
        snapshot: Arc<Mutex<Snapshot>>,
    ) -> Self {
        Self {
            store,
            make_sink,
            events,
            state,
            snapshot,
            last_sent: None,
            last_command: 0,
            engine: None,
            queue: Queue::default(),
            info: HashMap::new(),
            entries: HashMap::new(),
            next_key: 0,
            current: None,
            queued: None,
            resume: None,
            restore_pending: true,
            last_save: Instant::now(),
            last_publish: Instant::now(),
            dragged: None,
            wants_play: false,
            held: None,
            deferred: Vec::new(),
            scrubbing: false,
        }
    }

    fn run(mut self, rx: &Receiver<(u64, Command)>) {
        self.restore();
        self.publish(true);
        let mut next_tick = Instant::now();
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                // The engine stops here, off the caller's thread.
                Ok((_, Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => return,
                Ok((number, command)) => {
                    let mut held = None;
                    match command {
                        Command::Hold(done) => {
                            self.hold();
                            held = Some(done);
                        }
                        Command::Unhold => self.unhold(),
                        // Many a second, and nothing to tell: no state sent for them.
                        Command::ScrubTo(ms) => {
                            if self.scrubbing
                                && let Some(e) = self.engine.as_mut()
                            {
                                e.scrub_to(ms);
                            }
                            continue;
                        }
                        command if self.held.is_some() => {
                            self.deferred.push((number, command));
                            continue;
                        }
                        command => self.handle(command),
                    }
                    if number != INTERNAL {
                        self.last_command = number;
                    }
                    // Every call gets an answer at once, and the tick rate follows the state.
                    let active = self.publish(true);
                    next_tick = next_tick.min(Instant::now() + self.tick(active));
                    // Answered once the state says so.
                    if let Some(done) = held {
                        let _ = done.send(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    // Scrubbing: the engine is followed at the scrub's pace, the state goes out
                    // at the usual one.
                    if self.scrubbing && self.last_publish.elapsed() < TICK_ACTIVE {
                        let _ = self.follow();
                        next_tick = Instant::now() + TICK_SCRUB;
                        continue;
                    }
                    let active = self.publish(false);
                    if active && self.last_save.elapsed() >= SAVE_EVERY {
                        self.save_position();
                    }
                    next_tick = Instant::now() + self.tick(active);
                }
            }
        }
    }

    /// How long until the next tick: see [`TICK_SCRUB`].
    fn tick(&self, active: bool) -> Duration {
        if self.scrubbing {
            TICK_SCRUB
        } else {
            tick(active)
        }
    }

    fn handle(&mut self, command: Command) {
        // A scrub is the finger's alone: any other request (play, pause, a seek, a skip, the
        // queue) ends it, after the request, so the engine lets go only once what it asked
        // for has replaced the audio held. The library's news doesn't end it.
        let ends_scrub = !matches!(
            command,
            Command::ScrubStart(_)
                | Command::OutputsChanged(_)
                | Command::LibraryChanged
                | Command::PlaylistsChanged
        );
        self.handle_request(command);
        if ends_scrub {
            self.scrub_end();
        }
    }

    fn handle_request(&mut self, command: Command) {
        match command {
            Command::PlayAlbums { albums, track } => self.play_albums(&albums, track),
            Command::PlayPlaylist { id, entry } => self.play_playlist(id, entry),
            Command::PlayTrack(id) => self.play_track(id),
            Command::PlayNext(source) => self.insert(&source, Queue::play_next),
            Command::Add(source) => self.insert(&source, Queue::add),
            Command::Shuffle(which, view) => self.shuffle(which, view),
            Command::Play => {
                if let Some(ms) = self.resume
                    && !self.load(ms)
                {
                    return;
                }
                // Played to the end, with albums added after it since: on to them.
                if self.ended() && self.queue.skip_next() {
                    self.go();
                }
                // Nothing loaded (the queue emptied): the engine's last item stays silent.
                if self.current.is_none() {
                    return;
                }
                if let Some(e) = self.engine.as_mut() {
                    e.play();
                    self.wants_play = true;
                }
            }
            Command::Pause => {
                self.wants_play = false;
                if let Some(e) = self.engine.as_mut() {
                    e.pause();
                }
                self.save_position();
            }
            Command::OutputsChanged(change) => {
                if let Some(e) = self.engine.as_mut()
                    && change.needs_reopen(e.sink_info().device_id)
                {
                    e.reopen();
                }
            }
            Command::SeekTo(ms) => {
                if self.resume.is_some() {
                    self.resume = Some(ms);
                } else if let Some(e) = self.engine.as_mut() {
                    e.seek(ms);
                }
                self.save_position();
            }
            Command::ScrubStart(ms) => self.scrub_start(ms),
            // Let go: a seek to there, whether or not a scrub was on (none started without
            // focus, or ended mid-drag), but only in the track dragged on: not into one that
            // took its place meanwhile. `handle` ends the scrub after it.
            Command::ScrubEnd(at) => {
                self.follow();
                let dragged = self.dragged.take();
                if let Some(ms) = at
                    && dragged.is_some()
                    && self.queue.current() == dragged
                {
                    self.handle_request(Command::SeekTo(ms));
                }
            }
            Command::Next => {
                // Up to date first: the engine may have moved on since the last tick.
                self.follow();
                if self.queue.skip_next() {
                    self.go();
                }
            }
            Command::Previous => self.previous(),
            Command::NextAlbum => {
                self.follow();
                if self.queue.next_album() {
                    self.go();
                }
            }
            Command::SkipTo { block, index } => self.skip_to(block, index),
            Command::Remove(ids) => self.remove(&ids),
            Command::MoveNext(ids) => self.move_next(&ids),
            Command::LibraryChanged => {
                if self.restore_pending {
                    self.restore();
                } else {
                    self.renew();
                }
            }
            Command::PlaylistsChanged => {
                if !self.restore_pending {
                    self.renew();
                }
            }
            // Taken in `run`.
            Command::Shutdown | Command::Hold(_) | Command::Unhold | Command::ScrubTo(_) => {}
        }
    }

    /// Restores the saved queue, paused at its place, if the library is ready and nothing
    /// was queued meanwhile.
    fn restore(&mut self) {
        match self.store.load() {
            Ok(None) => {}
            Ok(Some((queue, ms))) => {
                self.restore_pending = false;
                if self.queue.is_empty() && !queue.is_empty() {
                    self.queue = queue;
                    self.resume = Some(ms);
                }
            }
            Err(e) => {
                self.restore_pending = false;
                self.error(e);
            }
        }
    }

    /// Queued albums, playlists and songs as the library has them now (a rescan while the app
    /// runs, or a playlist edited).
    fn renew(&mut self) {
        // Up to date first: the engine may have moved on since the last tick.
        let ended = self.ended();
        self.info.clear();
        let renewable: Vec<Block> = self
            .queue
            .blocks()
            .iter()
            .filter(|b| !matches!(b.kind, BlockKind::Shuffle(_)))
            .cloned()
            .collect();
        if renewable.is_empty() {
            return;
        }
        let before = self.queue.current().map(|(_, track)| track);
        for b in renewable {
            let now = match b.kind {
                BlockKind::Album(album) => self.store.album_now(b.id, album, &b.tracks),
                // A deleted playlist plays on as it was.
                BlockKind::Playlist {
                    id, seed, ref part, ..
                } => self.store.playlist_block(id, seed, part.clone()).map(|p| {
                    p.or(Some(NewBlock {
                        kind: b.kind,
                        tracks: b.tracks,
                    }))
                }),
                BlockKind::Track => self.store.track_now(b.id, b.tracks[0]),
                BlockKind::Shuffle(_) => continue,
            };
            match now {
                Ok(block) => self.queue.renew(b.id, block),
                Err(e) => self.error(e),
            }
        }
        let now = self.queue.current();
        let loaded = self.resume.is_none();
        let playing = self
            .current
            .filter(|_| loaded)
            .and_then(|k| self.entries.get_mut(&k));
        match (now, playing) {
            // Still on the track playing: at its new place, and what follows it queued anew.
            (Some((pos, track)), Some(entry)) if entry.track == track => {
                entry.pos = pos;
                if let Some(current) = self.current.filter(|_| !ended) {
                    self.queue_after(current);
                }
            }
            // The track playing is gone from the queue: on to where the queue is now.
            (Some(_), Some(_)) => {
                let _ = self.load(0);
            }
            // Not loaded (restored): from its start if it's another track now.
            (Some((_, track)), None) if !loaded && before != Some(track) => {
                self.resume = Some(0);
            }
            // Nothing left queued: nothing plays.
            (None, _) => self.stop(),
            _ => {}
        }
        self.save();
    }

    /// Pauses and drops the engine, closing every file it had open, to load the current
    /// track again where it was when playback starts.
    fn hold(&mut self) {
        if self.held.is_some() {
            return;
        }
        // The scrub's own decoder lets go of its file too.
        self.scrub_end();
        let loaded = self.resume.is_none() && self.current.is_some();
        let playing = loaded && self.wants_play && !self.ended();
        self.wants_play = false;
        if loaded {
            self.resume = self.position_ms();
        }
        self.engine = None;
        self.current = None;
        self.queued = None;
        self.entries.clear();
        self.held = Some(playing);
        self.save_position();
    }

    fn unhold(&mut self) {
        let Some(playing) = self.held.take() else {
            return;
        };
        if playing {
            self.handle(Command::Play);
        }
        for (number, command) in std::mem::take(&mut self.deferred) {
            self.handle(command);
            if number != INTERNAL {
                self.last_command = number;
            }
        }
    }

    /// Silences the engine and forgets what it holds (the queue emptied under it).
    fn stop(&mut self) {
        self.wants_play = false;
        if let Some(e) = self.engine.as_mut() {
            e.pause();
        }
        self.scrub_end();
        self.current = None;
        self.queued = None;
        self.entries.clear();
        self.resume = None;
    }

    fn play_albums(&mut self, albums: &[i64], track: Option<i64>) {
        let blocks = match self.store.album_blocks(albums) {
            Ok(blocks) if !blocks.is_empty() => blocks,
            Ok(_) => return self.error(format!("albums {albums:?} are gone")),
            Err(e) => return self.error(e),
        };
        let start = track
            .and_then(|t| blocks[0].tracks.iter().position(|&x| x == t))
            .unwrap_or(0);
        let before = self.queue.clone();
        self.queue.play(blocks, start);
        self.changed_or(before);
    }

    /// `play` on playlist `id`, from entry `entry`.
    fn play_playlist(&mut self, id: i64, entry: Option<i64>) {
        match self.store.playlist_block(id, None, Part::default()) {
            Ok(Some(block)) if !block.tracks.is_empty() => {
                let start = match entry.map(|e| self.store.playlist_start(id, e)) {
                    Some(Ok(Some(start))) => start,
                    Some(Err(e)) => return self.error(e),
                    _ => 0,
                };
                let before = self.queue.clone();
                self.queue.play(vec![block], start);
                self.changed_or(before);
            }
            Ok(_) => self.error(format!("playlist {id} has nothing to play")),
            Err(e) => self.error(e),
        }
    }

    /// `play` on track `id` alone.
    fn play_track(&mut self, id: i64) {
        match self.store.track_block(id) {
            Ok(Some(block)) => {
                let before = self.queue.clone();
                self.queue.play(vec![block], 0);
                self.changed_or(before);
            }
            Ok(None) => self.error(format!("track {id} is gone")),
            Err(e) => self.error(e),
        }
    }

    /// `play next` or `add to queue`: `source` put in by `put`.
    fn insert(&mut self, source: &Source, put: fn(&mut Queue, Vec<NewBlock>)) {
        let blocks = match source {
            Source::Albums(albums) => self.store.album_blocks(albums),
            Source::Playlist(id) => self
                .store
                .playlist_block(*id, None, Part::default())
                .map(|b| b.into_iter().collect()),
            Source::Track(id) => self.store.track_block(*id).map(|b| b.into_iter().collect()),
        };
        let blocks = match blocks {
            Ok(blocks) => blocks,
            Err(e) => return self.error(e),
        };
        self.restore_pending = false;
        // Up to date first: the engine may have moved on since the last tick.
        let ended = self.ended();
        let was_empty = self.queue.is_empty();
        put(&mut self.queue, blocks);
        if was_empty {
            // The first became current: loaded, to play.
            let _ = self.load(0);
        } else if let Some(current) = self.current.filter(|_| self.resume.is_none() && !ended) {
            // What follows the current track may have changed.
            self.queue_after(current);
        }
        self.save();
    }

    fn shuffle(&mut self, which: Shuffle, view: View) {
        let blocks = match self.store.shuffle(which, view, seed()) {
            Ok(blocks) => blocks,
            Err(e) => return self.error(e),
        };
        let before = self.queue.clone();
        self.queue.replace(blocks);
        if self.queue != before {
            self.changed_or(before);
        }
    }

    /// The queue changed by a user's choice: loads its current track, or (if none of it
    /// opens) goes back to `before`. Saves the queue.
    fn changed_or(&mut self, before: Queue) {
        self.restore_pending = false;
        if !self.load(0) {
            self.queue = before;
            return;
        }
        self.save();
    }

    fn previous(&mut self) {
        // Up to date first: the engine may have moved on since the last tick.
        self.follow();
        let heard = self.position_ms().unwrap_or(0);
        if heard > RESTART_AFTER_MS || !self.queue.skip_previous() {
            if self.resume.is_some() {
                self.resume = Some(0);
            } else if let Some(e) = self.engine.as_mut() {
                e.seek(0);
            }
            return;
        }
        self.go();
    }

    fn remove(&mut self, ids: &[u64]) {
        // Up to date first: the engine may have moved on since the last tick.
        let ended = self.ended();
        let before = self.queue.current().map(|(p, _)| p.block);
        self.queue.remove(ids);
        if self.queue.is_empty() {
            self.stop();
        } else if self.queue.current().map(|(p, _)| p.block) != before {
            // The current block went: the next one's start; none of it opening, silence
            // (not the removed one playing on).
            if self.load(0) {
                self.save_position();
            } else {
                self.stop();
            }
        } else if let Some(current) = self.current.filter(|_| self.resume.is_none() && !ended) {
            self.queue_after(current);
        }
        self.save();
    }

    fn move_next(&mut self, ids: &[u64]) {
        let ended = self.ended();
        self.queue.move_next(ids);
        if let Some(current) = self.current.filter(|_| self.resume.is_none() && !ended) {
            self.queue_after(current);
        }
        self.save();
    }

    fn skip_to(&mut self, block: u64, index: u32) {
        self.follow();
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let target = Pos {
            block,
            track: index,
        };
        if self
            .queue
            .block(target)
            .is_none_or(|b| index >= b.tracks.len())
        {
            return;
        }
        // Blocks before it leave, as if played.
        while self.queue.current().is_some_and(|(p, _)| p.block != block) {
            self.queue.next_block();
        }
        if self.queue.skip_to(index) {
            self.go();
        }
    }

    /// Whether the engine has played the queue to its end (followed first). Nothing is
    /// queued in it then: an ended engine would play it at once, with no audio focus.
    fn ended(&mut self) -> bool {
        self.follow().is_some_and(|s| s.state == State::Ended)
    }

    /// Plays on from the queue's current track (moved by a skip): loaded, from its start.
    fn go(&mut self) {
        let _ = self.load(0);
        self.save_position();
    }

    fn error(&self, message: String) {
        notify(|| self.events.playback_error(message));
    }

    /// Whether there's a saved queue still to restore that a save would overwrite.
    fn unrestored(&self) -> bool {
        self.restore_pending && self.queue.is_empty()
    }

    /// Saves the queue whole (its blocks changed).
    fn save(&mut self) {
        if self.unrestored() {
            return;
        }
        let ms = self.position_ms().unwrap_or(0);
        if let Err(e) = self.store.save(&self.queue, ms) {
            self.error(e);
        }
        self.last_save = Instant::now();
    }

    /// Saves where playback is.
    fn save_position(&mut self) {
        if self.unrestored() {
            return;
        }
        let ms = self.position_ms().unwrap_or(0);
        if let Err(e) = self.store.save_position(&self.queue, ms) {
            self.error(e);
        }
        self.last_save = Instant::now();
    }

    /// How far into its current track playback is.
    fn position_ms(&mut self) -> Option<u64> {
        if let Some(ms) = self.resume {
            return Some(ms);
        }
        let current = self.current?;
        let start = self.entries.get(&current).map_or(0, |e| e.start_ms);
        let p = self.engine.as_mut()?.update().position;
        Some(p.filter(|p| p.source == current).map_or(start, |p| p.ms))
    }

    /// The engine, made first if needed. A failure is reported and `None` returned.
    fn engine(&mut self) -> Option<&mut Engine> {
        if self.engine.is_none() {
            let config = EngineConfig {
                sink: SinkConfig {
                    content: ContentType::Music,
                    ..SinkConfig::default()
                },
                follow_source_rate: true,
                ..EngineConfig::default()
            };
            match Engine::new((self.make_sink)(), config) {
                Ok(engine) => self.engine = Some(engine),
                Err(e) => {
                    self.error(format!("audio output: {e}"));
                    return None;
                }
            }
        }
        self.engine.as_mut()
    }

    /// A track's title, for an error message.
    fn title(&mut self, id: i64) -> String {
        self.details(&[id])
            .pop()
            .map_or_else(|| format!("track {id}"), |t| t.title)
    }

    /// Starts fine scrubbing's sound at `ms` in the track heard (PLY-12): opened again, with
    /// its gain as it plays. Nothing if nothing is loaded or it won't open.
    fn scrub_start(&mut self, ms: u64) {
        self.scrub_end();
        self.follow();
        // The track dragged on, for the let-go; heard only while playing (paused, the drag is
        // silent: playback's focus is what lets a scrub sound).
        self.dragged = self.queue.current();
        if self.resume.is_some() || !self.wants_play || self.ended() {
            return;
        }
        let Some((pos, track)) = self
            .current
            .and_then(|k| self.entries.get(&k))
            .map(|e| (e.pos, e.track))
        else {
            return;
        };
        let in_album = self.queue.block(pos).is_some_and(|b| b.in_album(pos.track));
        let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.store.open(track, in_album)
        }))
        .unwrap_or_else(|_| Err("the file opener failed".into()));
        if let (Ok(decoder), Some(e)) = (opened, self.engine.as_mut()) {
            self.scrubbing = e.scrub_start(decoder, ms).is_ok();
        }
    }

    /// Ends a scrub, if one is on: playback goes on where it is held.
    fn scrub_end(&mut self) {
        if std::mem::take(&mut self.scrubbing)
            && let Some(e) = self.engine.as_mut()
        {
            e.scrub_end();
        }
    }

    /// Opens track `id`, at `pos`, as an entry starting `start_ms` in; a failure is
    /// reported and `None` returned.
    fn open(&mut self, pos: Pos, id: i64, start_ms: u64) -> Option<(Key, Item)> {
        let in_album = self.queue.block(pos).is_some_and(|b| b.in_album(pos.track));
        // A panic in the opener (a Kotlin exception through UniFFI) fails this track, not
        // the player.
        let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.store.open(id, in_album)
        }))
        .unwrap_or_else(|_| Err("the file opener failed".into()));
        match opened {
            Ok(decoder) => {
                self.next_key += 1;
                let key = self.next_key;
                self.entries.insert(
                    key,
                    Entry {
                        pos,
                        track: id,
                        start_ms,
                        duration_ms: decoder.duration_ms(),
                        format: decoder.format(),
                    },
                );
                let item = Item {
                    id: key,
                    decoder,
                    start_ms,
                };
                Some((key, item))
            }
            Err(e) => {
                let title = self.title(id);
                self.error(format!("{title}: {e}"));
                None
            }
        }
    }

    /// Makes the queue's current track the engine's (or the first after it that opens,
    /// each failure reported), `start_ms` in, keeping the playback state, and queues what
    /// follows it. False if none opens or there's no output.
    fn load(&mut self, mut start_ms: u64) -> bool {
        if self.engine().is_none() {
            return false;
        }
        loop {
            let Some((pos, id)) = self.queue.current() else {
                return false;
            };
            if let Some((key, item)) = self.open(pos, id, start_ms) {
                self.entries.retain(|k, _| *k == key);
                self.queued = None;
                if let Some(e) = self.engine.as_mut() {
                    e.set_current(item);
                }
                // A scrub is of the track that was heard: the new one ends it (after the load,
                // so nothing held of the old is heard).
                self.scrub_end();
                self.current = Some(key);
                self.resume = None;
                self.queue_after(key);
                return true;
            }
            if !self.queue.skip_next() {
                return false;
            }
            start_ms = 0;
        }
    }

    /// Queues in the engine the track after entry `after`'s, to follow it without a gap;
    /// nothing at the queue's end.
    fn queue_after(&mut self, after: Key) {
        if let Some(pos) = self.entries.get(&after).map(|e| e.pos) {
            self.queue_from(after, pos);
        }
    }

    /// Queues after entry `after` the first track after `pos` that opens (each failure
    /// reported); nothing at the queue's end.
    fn queue_from(&mut self, after: Key, mut pos: Pos) {
        let next = loop {
            let Some((at, id)) = self.queue.after(pos) else {
                break None;
            };
            if let Some(next) = self.open(at, id, 0) {
                break Some(next);
            }
            pos = at;
        };
        let key = next.as_ref().map(|(k, _)| *k);
        if let Some(e) = self.engine.as_mut() {
            e.set_next(after, next.map(|(_, item)| item));
        }
        self.queued = Some((after, key));
    }

    /// The engine moved on by itself to `pos`: true if the queue moved there. Past tracks
    /// that failed to open it may be further into the next block than its start.
    fn reached(&mut self, pos: Pos) -> bool {
        if self.queue.reached(pos) {
            return true;
        }
        let next = self.queue.blocks().get(1).map(|b| b.id);
        next == Some(pos.block) && self.queue.next_block() && self.queue.skip_to(pos.track)
    }

    /// Follows the engine: a new current entry moves the queue on and queues what follows
    /// it; a failed one is reported and skipped.
    fn follow(&mut self) -> Option<Status> {
        let engine = self.engine.as_mut()?;
        let status = engine.update();
        let events = engine.take_events();
        // Moved on by itself to the entry queued. (Until the engine has taken a new
        // current entry it may still report the one before, no longer held: ignored.)
        if let Some(now) = status.current
            && self.current != Some(now)
            && let Some(pos) = self.entries.get(&now).map(|e| e.pos)
        {
            self.current = Some(now);
            self.entries.retain(|k, _| *k == now);
            self.queued = None;
            if self.reached(pos) {
                self.save_position();
            } else {
                // A place the queue no longer has next (blocks were put in between): the
                // queue's next track instead.
                if self.queue.skip_next() {
                    self.go();
                }
                return self.engine.as_mut().map(Engine::update);
            }
        }
        for event in events {
            if let EngineEvent::Failed { id, error, .. } = event
                && let Some(track) = self.entries.get(&id).map(|e| e.track)
            {
                let title = self.title(track);
                self.error(format!("{title}: {error}"));
                // The one playing failed: on to the next.
                if Some(id) == self.current {
                    if self.queue.skip_next() {
                        self.go();
                    }
                    return self.engine.as_mut().map(Engine::update);
                }
                // One queued: the track after it instead (reopening it would fail again).
                if let Some((after, Some(next))) = self.queued
                    && next == id
                    && let Some(pos) = self.entries.remove(&id).map(|e| e.pos)
                {
                    self.queue_from(after, pos);
                }
            }
        }
        if let Some(current) = self.current
            && self.queued.is_none_or(|(after, _)| after != current)
        {
            self.queue_after(current);
        }
        Some(status)
    }

    /// Track details for `ids`, from the cache or the library; ones gone are left out.
    fn details(&mut self, ids: &[i64]) -> Vec<QueueTrack> {
        let missing: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !self.info.contains_key(id))
            .collect();
        if !missing.is_empty() {
            // Full: start over, with all of `ids` (not only the missing ones).
            let missing = if self.info.len() + missing.len() > INFO_CACHE {
                self.info.clear();
                ids.to_vec()
            } else {
                missing
            };
            match self.store.tracks(&missing) {
                Ok(tracks) => self.info.extend(tracks.into_iter().map(|t| (t.id, t))),
                Err(e) => self.error(e),
            }
        }
        ids.iter()
            .filter_map(|id| self.info.get(id).cloned())
            .collect()
    }

    /// The queue's window ([`PlayerState::queue`]) and the current track's index in it.
    fn window(&mut self) -> (Vec<QueueItem>, Option<u32>) {
        let Some((pos, _)) = self.queue.current() else {
            return (Vec::new(), None);
        };
        let first = &self.queue.blocks()[0];
        let from = pos.track.saturating_sub(WINDOW_BEFORE);
        let mut places: Vec<(Pos, i64)> = (from..pos.track)
            .map(|track| {
                (
                    Pos {
                        block: first.id,
                        track,
                    },
                    first.tracks[track],
                )
            })
            .collect();
        let index = places.len();
        places.extend(self.queue.upcoming(WINDOW_AFTER + 1));
        let ids: Vec<i64> = places.iter().map(|&(_, id)| id).collect();
        self.details(&ids);
        let items = places
            .into_iter()
            .map(|(p, id)| QueueItem {
                block: p.block,
                index: u32::try_from(p.track).unwrap_or(u32::MAX),
                // A track gone from the library since it was queued: a blank.
                track: self.info.get(&id).cloned().unwrap_or_else(|| blank(id)),
            })
            .collect();
        (items, u32::try_from(index).ok())
    }

    /// The current entry's way out, once it's heard: before that the stream may still be
    /// one about to reopen at its rate.
    fn stream_info(&self, entry: Option<&Entry>, heard: bool) -> Option<StreamInfo> {
        let entry = entry.filter(|_| heard)?;
        let sink = self.engine.as_ref()?.sink_info();
        (sink.sample_rate > 0).then(|| StreamInfo {
            decoded_rate: entry.format.sample_rate,
            decoded_channels: u32::from(entry.format.channels),
            output_rate: sink.sample_rate,
            output_channels: u32::from(sink.channels),
            device_id: sink.device_id,
            mixed: sink
                .sharing
                .map(|s| s == tonearm::sink::SharingMode::Shared),
        })
    }

    /// Builds the state from the engine's and the queue's and publishes it if it changed
    /// (or `always`). Returns whether playback is active (for the tick rate).
    fn publish(&mut self, always: bool) -> bool {
        self.last_publish = Instant::now();
        let status = self.follow();
        let queue_version = {
            let mut snapshot = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
            if snapshot.queue != self.queue {
                snapshot.queue = self.queue.clone();
                snapshot.version += 1;
            }
            snapshot.version
        };
        let (queue, index) = self.window();
        let loaded = self.resume.is_none();
        let entry = self
            .current
            .filter(|_| loaded)
            .and_then(|k| self.entries.get(&k));
        let heard = status
            .and_then(|s| s.position)
            .is_some_and(|p| Some(p.source) == self.current);
        let position_ms = match self.resume {
            Some(ms) => Some(ms),
            None => entry.map(|e| {
                status
                    .and_then(|s| s.position)
                    .filter(|p| Some(p.source) == self.current)
                    .map_or(e.start_ms, |p| p.ms)
            }),
        };
        let duration_ms = entry.and_then(|e| e.duration_ms).or_else(|| {
            index
                .and_then(|i| queue.get(usize::try_from(i).ok()?))
                .map(|q| q.track.duration_ms)
        });
        let state = PlayerState {
            // A restored queue not loaded yet: idle, at its place.
            state: status
                .filter(|_| loaded)
                .map_or(PlaybackState::Idle, |s| s.state.into()),
            block_tracks: index.and_then(|_| {
                let first = self.queue.blocks().first()?;
                u32::try_from(first.tracks.len()).ok()
            }),
            queue,
            index,
            queue_version,
            position_ms,
            duration_ms,
            audio_session_id: self.engine.as_ref().and_then(|e| e.sink_info().session_id),
            last_command: self.last_command,
            underruns: status.map_or(0, |s| s.underruns),
            xruns: status.map_or(0, |s| s.xruns),
            stream: self.stream_info(entry, heard),
            scrubbing: self.scrubbing,
        };
        let active = matches!(
            state.state,
            PlaybackState::Playing | PlaybackState::Buffering
        );
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
        if always || self.last_sent.as_ref() != Some(&state) || active {
            self.last_sent = Some(state.clone());
            notify(|| self.events.player_state(state));
        }
        active
    }
}

/// A track with no details (gone from the library since it was queued).
fn blank(id: i64) -> QueueTrack {
    QueueTrack {
        id,
        title: String::new(),
        artist: String::new(),
        album: String::new(),
        album_id: 0,
        album_artist: String::new(),
        duration_ms: 0,
        cover_path: None,
    }
}

/// A shuffle's seed: the clock, for a new order each time.
fn seed() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    now.as_secs().rotate_left(32) ^ u64::from(now.subsec_nanos())
}

fn tick(active: bool) -> Duration {
    if active { TICK_ACTIVE } else { TICK_IDLE }
}

/// The tick while scrubbing: the engine hands the scrub's decoded windows on as it updates,
/// so the sound reaches a finger that has stopped moving at once, not a tick later. The state
/// still goes out only every [`TICK_ACTIVE`].
const TICK_SCRUB: Duration = Duration::from_millis(20);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use tonearm::decode::{DecodeError, Format};

    /// Silence for `total` frames (`frames` of them left), or a failure on its first chunk.
    struct Fake {
        total: u64,
        frames: u64,
        fail: bool,
    }

    impl Decoder for Fake {
        fn format(&self) -> Format {
            Format {
                sample_rate: 48_000,
                channels: 2,
            }
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(self.total / 48)
        }
        fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<bool, DecodeError> {
            out.clear();
            if self.fail {
                return Err(DecodeError::Damaged("broken".into()));
            }
            let n = self.frames.min(480);
            self.frames -= n;
            out.resize(usize::try_from(n).unwrap() * 2, 0.0);
            Ok(n > 0)
        }
        fn seek(&mut self, ms: u64) -> Result<u64, DecodeError> {
            self.frames = self.total.saturating_sub(ms * 48);
            Ok(ms)
        }
    }

    fn album(id: i64) -> Option<Vec<i64>> {
        match id {
            1 => Some(vec![11, 12, 13]),
            2 => Some(vec![21, 22, 23]),
            3 => Some(vec![31, 32]),
            4 => Some(vec![41]),
            // Long tracks: still playing when a loaded machine gets round to looking.
            5 => Some(vec![51, 52]),
            _ => None,
        }
    }

    /// What the fake store saw and holds, shared with the test.
    #[derive(Default)]
    struct Shared {
        opens: AtomicU32,
        /// Tracks opened, with whether as part of an album.
        opened: Mutex<Vec<(i64, bool)>>,
        saved: Mutex<Option<(Queue, u64)>>,
        saves: AtomicU32,
        /// The library has tracks.
        ready: AtomicBool,
        /// Album 3 regrouped by a rescan: track 30 added before its tracks.
        regrouped: AtomicBool,
        /// Every album gone from the library (its folder removed).
        emptied: AtomicBool,
        /// Playlist 1 edited: its first entry (track 41) removed; or deleted.
        edited: AtomicBool,
        deleted: AtomicBool,
    }

    /// Album 1: tracks 11, 12 (fails decoding), 13 (2 s). Album 2: tracks 21 and 22, which
    /// don't open, and 23, whose opener panics. Album 3: 31, 32. Album 4: 41. Tracks are
    /// 200 ms but for 13; opens of 12 are counted.
    struct FakeStore(Arc<Shared>);

    impl Store for FakeStore {
        fn album_blocks(&self, ids: &[i64]) -> Result<Vec<NewBlock>, String> {
            if ids == [9] {
                return Err("gone".into());
            }
            Ok(ids
                .iter()
                .filter_map(|&id| {
                    let mut tracks = album(id)?;
                    if id == 3 && self.0.regrouped.load(Ordering::SeqCst) {
                        tracks.insert(0, 30);
                    }
                    Some(NewBlock {
                        kind: BlockKind::Album(id),
                        tracks,
                    })
                })
                .collect())
        }
        fn shuffle(&self, which: Shuffle, _: View, _: u64) -> Result<Vec<NewBlock>, String> {
            Ok(match which {
                Shuffle::Songs => vec![NewBlock {
                    kind: BlockKind::Shuffle(None),
                    tracks: vec![32, 41, 31],
                }],
                Shuffle::Albums => self.album_blocks(&[4, 3])?,
            })
        }
        fn album_now(&self, _: u64, album: i64, _: &[i64]) -> Result<Option<NewBlock>, String> {
            if self.0.emptied.load(Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(self.album_blocks(&[album])?.pop())
        }
        /// Playlist 1: track 41 (entry 1), then album 3 (entry 2); edited, only album 3.
        /// Playlist 2 has nothing to play; 9 fails.
        fn playlist_block(
            &self,
            id: i64,
            seed: Option<u64>,
            part: Part,
        ) -> Result<Option<NewBlock>, String> {
            if self.0.deleted.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let entries: Vec<(i64, Vec<i64>)> = match id {
                1 if self.0.edited.load(Ordering::SeqCst) => vec![(2, vec![31, 32])],
                1 => vec![(1, vec![41]), (2, vec![31, 32])],
                2 => Vec::new(),
                9 => return Err("gone".into()),
                _ => return Ok(None),
            };
            let (mut tracks, mut albums, mut starts, mut ids) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for (e, t) in entries.iter().filter(|(e, _)| part.holds(*e)) {
                starts.push(tracks.len());
                ids.push(*e);
                albums.extend(t.iter().map(|_| t.len() > 1));
                tracks.extend(t);
            }
            Ok(Some(NewBlock {
                kind: BlockKind::Playlist {
                    id,
                    seed,
                    part,
                    albums,
                    starts,
                    entries: ids,
                },
                tracks,
            }))
        }
        /// Any track of an album, while the library has them; 99 fails.
        fn track_block(&self, id: i64) -> Result<Option<NewBlock>, String> {
            if id == 99 {
                return Err("gone".into());
            }
            let known = (1..=5).filter_map(album).any(|t| t.contains(&id));
            Ok(
                (known && !self.0.emptied.load(Ordering::SeqCst)).then(|| NewBlock {
                    kind: BlockKind::Track,
                    tracks: vec![id],
                }),
            )
        }
        fn track_now(&self, _: u64, track: i64) -> Result<Option<NewBlock>, String> {
            self.track_block(track)
        }
        /// Playlist 1's entries: 41, then album 3 (from its track 1); 9 fails.
        fn playlist_start(&self, _: i64, entry: i64) -> Result<Option<usize>, String> {
            match entry {
                1 => Ok(Some(0)),
                2 => Ok(Some(1)),
                9 => Err("gone".into()),
                _ => Ok(None),
            }
        }
        fn tracks(&self, ids: &[i64]) -> Result<Vec<QueueTrack>, String> {
            Ok(ids
                .iter()
                .map(|&id| QueueTrack {
                    id,
                    title: format!("t{id}"),
                    artist: String::new(),
                    album: String::new(),
                    album_id: id / 10,
                    album_artist: String::new(),
                    duration_ms: 200,
                    cover_path: None,
                })
                .collect())
        }
        fn open(&self, id: i64, in_album: bool) -> Result<Box<dyn Decoder>, String> {
            if id == 12 {
                self.0.opens.fetch_add(1, Ordering::SeqCst);
            }
            self.0.opened.lock().unwrap().push((id, in_album));
            match id {
                21 | 22 => Err("can't open the file".into()),
                23 => panic!("a Kotlin exception"),
                _ => Ok(Box::new(Fake {
                    total: if id == 13 || id / 10 == 5 {
                        96_000
                    } else {
                        9600
                    },
                    frames: if id == 13 || id / 10 == 5 {
                        96_000
                    } else {
                        9600
                    },
                    fail: id == 12,
                })),
            }
        }
        fn load(&self) -> Result<Option<(Queue, u64)>, String> {
            if !self.0.ready.load(Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(Some(
                self.0.saved.lock().unwrap().clone().unwrap_or_default(),
            ))
        }
        fn save(&self, queue: &Queue, position_ms: u64) -> Result<(), String> {
            self.0.saves.fetch_add(1, Ordering::SeqCst);
            *self.0.saved.lock().unwrap() = Some((queue.clone(), position_ms));
            Ok(())
        }
        fn save_position(&self, queue: &Queue, position_ms: u64) -> Result<(), String> {
            self.save(queue, position_ms)
        }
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

    fn player_with(shared: &Arc<Shared>) -> (Player, Arc<Events>) {
        let events = Arc::new(Events::default());
        let p = Player::start(
            Box::new(FakeStore(Arc::clone(shared))),
            Box::new(|| Box::new(tonearm::null::NullSink::new(48_000, 2))),
            Arc::clone(&events) as Arc<dyn PlayerEvents>,
        )
        .unwrap();
        (p, events)
    }

    fn player() -> (Player, Arc<Events>, Arc<Shared>) {
        let shared = Arc::new(Shared::default());
        shared.ready.store(true, Ordering::SeqCst);
        let (p, events) = player_with(&shared);
        (p, events, shared)
    }

    fn wait(p: &Player, what: &str, f: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let s = p.state();
            if f(&s) {
                return s;
            }
            assert!(Instant::now() < until, "waited for {what}: {s:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The current track's id.
    fn now(s: &PlayerState) -> Option<i64> {
        s.queue
            .get(usize::try_from(s.index?).ok()?)
            .map(|q| q.track.id)
    }

    /// The window's track ids.
    fn ids(s: &PlayerState) -> Vec<i64> {
        s.queue.iter().map(|q| q.track.id).collect()
    }

    /// Every track the player made current, in order, each once at each place.
    fn heard(events: &Events) -> Vec<i64> {
        let mut out: Vec<(u64, u32, i64)> = Vec::new();
        for s in events.states.lock().unwrap().iter() {
            if let Some(q) = s.index.and_then(|i| s.queue.get(usize::try_from(i).ok()?))
                && out.last() != Some(&(q.block, q.index, q.track.id))
            {
                out.push((q.block, q.index, q.track.id));
            }
        }
        out.into_iter().map(|(_, _, id)| id).collect()
    }

    #[test]
    fn held_while_files_are_written_it_lets_go_and_plays_on() {
        let (p, _events, shared) = player();
        // Album 5's long tracks: still on the first when held, however slow the run.
        p.play_albums(vec![5], None);
        let cmd = p.play();
        wait(&p, "playing", |s| {
            s.last_command >= cmd && s.state == PlaybackState::Playing
        });
        assert!(p.hold());
        let held = p.state();
        // Nothing loaded: its decoders, and their files, are gone.
        assert_eq!(held.state, PlaybackState::Idle);
        assert_eq!(now(&held), Some(51));
        let opens = shared.opened.lock().unwrap().len();
        // Commands wait for the write.
        let next = p.next();
        thread::sleep(Duration::from_millis(50));
        assert!(p.state().last_command < next);
        assert_eq!(shared.opened.lock().unwrap().len(), opens);
        p.unhold();
        let s = wait(&p, "on, then the next", |s| s.last_command >= next);
        assert_eq!(now(&s), Some(52), "on past where it was");
        wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        // Not playing when held: it stays paused after.
        let cmd = p.pause();
        let ps = wait(&p, "paused", |s| s.last_command >= cmd);
        let paused = now(&ps);
        assert!(p.hold());
        let cmd = p.unhold();
        let s = wait(&p, "unheld", |s| s.last_command >= cmd);
        assert_eq!(s.state, PlaybackState::Idle);
        assert_eq!(now(&s), paused);
    }

    #[test]
    fn a_scrub_holds_playback_until_the_seek_where_it_lets_go() {
        let (p, _events, shared) = player();
        p.play_albums(vec![5], None);
        let cmd = p.play();
        wait(&p, "playing", |s| {
            s.last_command >= cmd
                && s.state == PlaybackState::Playing
                && s.position_ms.is_some_and(|ms| ms > 0)
        });
        let opens = shared.opened.lock().unwrap().len();
        let cmd = p.scrub_start(1000);
        let s = wait(&p, "scrubbing", |s| s.last_command >= cmd);
        assert!(s.scrubbing);
        // The track heard, opened again with its album gain.
        assert_eq!(shared.opened.lock().unwrap()[opens..], [(51, true)]);
        // Held: the position stays (read after a tick, past the 10 ms fade out).
        let _ = s;
        thread::sleep(Duration::from_millis(300));
        let held = p.state().position_ms;
        p.scrub_to(2000);
        p.scrub_to(4000);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(p.state().position_ms, held);
        // Let go without a seek: on from where it held.
        let cmd = p.scrub_end(None);
        let held = held.unwrap();
        wait(&p, "on from the hold", |s| {
            s.last_command >= cmd && s.position_ms.is_some_and(|ms| ms > held)
        });
        // Let go where the finger is (the track is 2 s): on from there.
        p.scrub_start(500);
        p.scrub_to(1500);
        let cmd = p.scrub_end(Some(1500));
        let s = wait(&p, "on from where it let go", |s| {
            s.last_command >= cmd && s.position_ms.is_some_and(|ms| ms >= 1500)
        });
        assert_eq!(now(&s), Some(51));
        assert!(!s.scrubbing);
        // A seek ends one too.
        p.scrub_start(500);
        let cmd = p.seek_to(200);
        assert!(!wait(&p, "sought", |s| s.last_command >= cmd).scrubbing);
        // Any other request ends a scrub: a pause, a previous that only restarts the track, a
        // new track. The scrub's moves do nothing after.
        p.scrub_start(500);
        let cmd = p.pause();
        let s = wait(&p, "paused", |s| {
            s.last_command >= cmd && s.state == PlaybackState::Paused
        });
        assert!(!s.scrubbing);
        // Paused, a drag is silent, and its let-go still seeks there.
        let cmd = p.scrub_start(500);
        assert!(!wait(&p, "dragging", |s| s.last_command >= cmd).scrubbing);
        let cmd = p.scrub_end(Some(1200));
        wait(&p, "sought without a scrub", |s| {
            s.last_command >= cmd && s.position_ms.is_some_and(|ms| ms >= 1200)
        });
        // Playing again: a previous (only restarting the track) or a next ends a scrub.
        let cmd = p.play();
        wait(&p, "playing again", |s| {
            s.last_command >= cmd && s.state == PlaybackState::Playing
        });
        let cmd = p.scrub_start(500);
        assert!(wait(&p, "scrubbing", |s| s.last_command >= cmd).scrubbing);
        let cmd = p.previous();
        assert!(!wait(&p, "restarted", |s| s.last_command >= cmd).scrubbing);
        let cmd = p.scrub_start(500);
        assert!(wait(&p, "scrubbing", |s| s.last_command >= cmd).scrubbing);
        let cmd = p.next();
        let s = wait(&p, "next", |s| s.last_command >= cmd);
        assert_eq!(now(&s), Some(52));
        // The finger, dragged on 51, lets go now: 52 isn't sought to its place.
        let cmd = p.scrub_end(Some(1500));
        let s = wait(&p, "let go", |s| s.last_command >= cmd);
        assert!(s.position_ms.is_some_and(|ms| ms < 1500));
        // Not held by the scrub any more: it plays.
        let cmd = p.play();
        wait(&p, "52 playing", |s| {
            s.last_command >= cmd && now(s) == Some(52) && s.position_ms.is_some_and(|ms| ms > 100)
        });
        // 52 queued again next: the let-go of a drag on this 52 doesn't seek in the other.
        let cmd = p.play_next(Source::Track(52));
        wait(&p, "52 again next", |s| s.last_command >= cmd);
        let cmd = p.scrub_start(500);
        assert!(wait(&p, "scrubbing", |s| s.last_command >= cmd).scrubbing);
        let cmd = p.next();
        let s = wait(&p, "the other 52", |s| s.last_command >= cmd);
        assert_eq!(now(&s), Some(52));
        let cmd = p.scrub_end(Some(1500));
        let s = wait(&p, "let go", |s| s.last_command >= cmd);
        assert!(s.position_ms.is_some_and(|ms| ms < 1500));
    }

    #[test]
    fn a_playlist_plays_its_tracks_each_with_its_gain() {
        let (p, events, shared) = player();
        p.play_albums(vec![1], None);
        p.add(Source::Albums(vec![4]));
        // Replaces album 1; album 4 stays after it.
        p.play_playlist(1, None);
        p.play();
        wait(&p, "the end", |s| s.state == PlaybackState::Ended);
        // Album 1 was loaded, not played.
        assert_eq!(heard(&events), [11, 41, 31, 32, 41]);
        let mut opened = shared.opened.lock().unwrap().clone();
        opened.retain(|&(id, _)| id / 10 != 1);
        assert_eq!(opened, [(41, false), (31, true), (32, true), (41, true)]);
        assert!(events.errors.lock().unwrap().is_empty());
        // From a tapped entry: album 3's start.
        let cmd = p.play_playlist(1, Some(2));
        let s = wait(&p, "from album 3", |s| s.last_command >= cmd);
        assert_eq!(now(&s), Some(31));
        // A gone entry: from the start; a failure: reported.
        let cmd = p.play_playlist(1, Some(5));
        let s = wait(&p, "from the start", |s| s.last_command >= cmd);
        assert_eq!(now(&s), Some(41));
        // `next album`: the playlist's next entry (QUE-9).
        let cmd = p.next_album();
        assert_eq!(
            now(&wait(&p, "album 3", |s| s.last_command >= cmd)),
            Some(31)
        );
        p.play_playlist(1, Some(9));
        // Nothing to play, or gone: an error, and the queue as it was.
        p.play_playlist(2, None);
        p.play_playlist(9, None);
        let cmd = p.play_playlist(3, None);
        wait(&p, "the commands", |s| s.last_command >= cmd);
        assert_eq!(events.errors.lock().unwrap().len(), 4);
    }

    #[test]
    fn play_next_in_a_playlist_plays_before_its_next_entry() {
        let (p, events, _shared) = player();
        p.play_playlist(1, None);
        p.add(Source::Albums(vec![5]));
        let cmd = p.play_next(Source::Albums(vec![3]));
        let s = wait(&p, "queued", |s| s.last_command >= cmd);
        // After the playing entry (track 41), before the playlist's album 3 entry.
        assert_eq!(ids(&s), [41, 31, 32, 31, 32, 51, 52]);
        assert_eq!(now(&s), Some(41));
        let cmd = p.playlists_changed();
        let s = wait(&p, "renewed", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 31, 32, 31, 32, 51, 52]);
        assert!(events.errors.lock().unwrap().is_empty());
    }

    #[test]
    fn a_queued_playlist_follows_its_edits() {
        let (p, _events, shared) = player();
        p.play_albums(vec![4], None);
        p.play_next(Source::Playlist(1));
        let cmd = p.add(Source::Playlist(3));
        let s = wait(&p, "queued", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 41, 31, 32]);
        shared.edited.store(true, Ordering::SeqCst);
        let cmd = p.playlists_changed();
        let s = wait(&p, "renewed", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 31, 32]);
        // Deleted, it stays as it was.
        shared.deleted.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        let s = wait(&p, "kept", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 31, 32]);
        // A failure to add is reported.
        let cmd = p.add(Source::Playlist(9));
        wait(&p, "the add", |s| s.last_command >= cmd);
    }

    #[test]
    fn a_song_plays_alone_with_track_gain() {
        let (p, events, shared) = player();
        p.play_track(41);
        p.add(Source::Track(31));
        let cmd = p.play_next(Source::Track(32));
        let s = wait(&p, "queued", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 32, 31]);
        p.play();
        wait(&p, "the end", |s| {
            s.state == PlaybackState::Ended && now(s) == Some(31)
        });
        assert_eq!(heard(&events), [41, 32, 31]);
        // Each with track gain (31 was opened early too, queued next before 32 came first).
        assert!(
            shared
                .opened
                .lock()
                .unwrap()
                .iter()
                .all(|&(_, album)| !album)
        );
        // Gone, or failing: an error each, and nothing changes.
        p.play_track(7);
        p.play_track(99);
        let cmd = p.add(Source::Track(99));
        wait(&p, "the failures", |s| s.last_command >= cmd);
        assert_eq!(events.errors.lock().unwrap().len(), 3);
        // A song queued and then gone from the library leaves the queue (with the album: the
        // whole library is gone).
        p.play_albums(vec![4], None);
        let cmd = p.add(Source::Track(13));
        assert_eq!(ids(&wait(&p, "added", |s| s.last_command >= cmd)), [41, 13]);
        shared.emptied.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        assert_eq!(
            ids(&wait(&p, "renewed", |s| s.last_command >= cmd)),
            Vec::<i64>::new()
        );
    }

    #[test]
    fn a_track_that_fails_decoding_is_skipped_once() {
        let (p, events, shared) = player();
        p.play_albums(vec![1], None);
        p.play();
        let end = wait(&p, "the end", |s| {
            s.state == PlaybackState::Ended && now(s) == Some(13)
        });
        let states: Vec<(PlaybackState, Option<i64>)> = events
            .states
            .lock()
            .unwrap()
            .iter()
            .map(|s| (s.state, now(s)))
            .collect();
        // The last track plays after the failure (not only becomes current).
        assert!(
            states.contains(&(PlaybackState::Playing, Some(13))),
            "{states:?}"
        );
        assert_eq!(end.index, Some(2));
        // Track 3 of 3.
        assert_eq!(end.block_tracks, Some(3));
        // Opened once, failed, and the track after it queued instead of it again.
        assert_eq!(shared.opens.load(Ordering::SeqCst), 1);
        assert_eq!(
            events.errors.lock().unwrap().clone(),
            ["t12: damaged audio: broken"]
        );
    }

    #[test]
    fn an_output_change_reopens_only_a_stream_on_the_wrong_device() {
        let change = |added: &[i32], removed: &[i32], routed: Option<&[i32]>| OutputChange {
            added: added.to_vec(),
            removed: removed.to_vec(),
            routed: routed.map(<[i32]>::to_vec),
        };
        // Android says where music goes: reopen unless the stream is there.
        assert!(change(&[5], &[], Some(&[5])).needs_reopen(Some(2)));
        assert!(!change(&[5], &[], Some(&[5])).needs_reopen(Some(5)));
        assert!(
            !change(&[7], &[], Some(&[2])).needs_reopen(Some(2)),
            "not the route"
        );
        // Without the route: plugged in, the new device takes over unless already reopened
        // there; unplugged, only the stream's own device matters.
        assert!(change(&[5], &[], None).needs_reopen(Some(2)));
        assert!(!change(&[5], &[], None).needs_reopen(Some(5)));
        assert!(change(&[], &[5], None).needs_reopen(Some(5)));
        assert!(!change(&[], &[5], None).needs_reopen(Some(2)));
        assert!(!change(&[], &[], None).needs_reopen(Some(2)));
        // A stream that doesn't say: reopen.
        assert!(change(&[], &[5], None).needs_reopen(None));
    }

    #[test]
    fn a_changed_output_reopens_and_plays_on() {
        let (p, _events, _) = player();
        // No engine yet: nothing to reopen.
        let cmd = p.outputs_changed(OutputChange::default());
        wait(&p, "ignored", |s| s.last_command >= cmd);
        let cmd = p.play_albums(vec![3], None);
        wait(&p, "loaded", |s| s.last_command >= cmd);
        p.play();
        wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        let cmd = p.outputs_changed(OutputChange::default());
        wait(&p, "reopened", |s| s.last_command >= cmd);
        // On through the album, gapless track included, to its end.
        let s = wait(&p, "the second track", |s| now(s) == Some(32));
        assert_eq!(s.queue.len(), 2);
        wait(&p, "ended", |s| s.state == PlaybackState::Ended);
        // Ended: the stream stops, and the next album opens one.
        let cmd = p.outputs_changed(OutputChange::default());
        wait(&p, "stopped", |s| s.last_command >= cmd);
        p.play_albums(vec![4], None);
        p.play();
        // Heard on a stream opened for it.
        wait(&p, "the next album", |s| {
            now(s) == Some(41) && s.stream.is_some()
        });
    }

    #[test]
    fn an_album_that_wont_open_leaves_what_plays() {
        let (p, events, _) = player();
        let cmd = p.play_albums(vec![1], None);
        wait(&p, "loaded", |s| s.last_command >= cmd);
        p.play();
        wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        let cmd = p.play_albums(vec![2], None);
        let s = wait(&p, "tried", |s| s.last_command >= cmd);
        assert_eq!(s.queue[0].track.id, 11);
        assert_eq!(s.state, PlaybackState::Playing);
        let errors = events.errors.lock().unwrap().clone();
        assert_eq!(
            errors,
            [
                "t21: can't open the file",
                "t22: can't open the file",
                "t23: the file opener failed"
            ]
        );
        // Still answering.
        let cmd = p.pause();
        assert_eq!(
            wait(&p, "paused", |s| s.last_command >= cmd).state,
            PlaybackState::Paused
        );
        // A gone album: reported, nothing changes.
        let cmd = p.play_albums(vec![9], None);
        assert_eq!(
            wait(&p, "gone", |s| s.last_command >= cmd).queue[0]
                .track
                .id,
            11
        );
    }

    #[test]
    fn blocks_play_on_into_each_other_and_leave() {
        let (p, events, shared) = player();
        // Two albums selected: a block each, then one added and one put next.
        let cmd = p.play_albums(vec![3, 4], Some(32));
        let s = wait(&p, "loaded", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), now(&s)), (vec![31, 32, 41], Some(32)));
        p.add(Source::Albums(vec![1]));
        let cmd = p.play_next(Source::Albums(vec![4]));
        let s = wait(&p, "queued", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [31, 32, 41, 41, 11, 12, 13]);
        p.play();
        wait(&p, "album 1", |s| now(s) == Some(11));
        // Album 3's block left the queue once album 4's started.
        let s = p.state();
        assert_eq!(ids(&s)[..2], [11, 12]);
        assert_eq!(heard(&events)[..4], [32, 41, 41, 11]);
        // Albums play with album gain.
        assert!(
            shared
                .opened
                .lock()
                .unwrap()
                .iter()
                .all(|&(_, album)| album)
        );
        // `next album` from the last block: nothing.
        let cmd = p.next_album();
        assert_eq!(now(&wait(&p, "still", |s| s.last_command >= cmd)), Some(11));
    }

    #[test]
    fn put_next_while_the_next_track_is_queued() {
        let (p, events, _) = player();
        // 31 playing, 32 queued in the engine; album 4 put after this block, album 1 after.
        p.play_albums(vec![3], None);
        p.add(Source::Albums(vec![1]));
        p.play();
        wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        p.play_next(Source::Albums(vec![4]));
        wait(&p, "album 1", |s| now(s) == Some(11));
        assert_eq!(heard(&events)[..4], [31, 32, 41, 11]);
    }

    #[test]
    fn shuffles_replace_the_queue() {
        let (p, _, shared) = player();
        p.play_albums(vec![1], None);
        let cmd = p.shuffle(Shuffle::Songs, View::Library);
        let s = wait(&p, "shuffled", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), now(&s)), (vec![32, 41, 31], Some(32)));
        // A song shuffle plays with track gain.
        assert!(shared.opened.lock().unwrap().contains(&(32, false)));
        let cmd = p.shuffle(Shuffle::Albums, View::Library);
        let s = wait(&p, "shuffled", |s| s.last_command >= cmd);
        assert_eq!(ids(&s), [41, 31, 32]);
        // Skips: next into the next block, previous within it, a later block's track.
        let cmd = p.next();
        assert_eq!(now(&wait(&p, "next", |s| s.last_command >= cmd)), Some(31));
        let cmd = p.next();
        assert_eq!(now(&wait(&p, "next", |s| s.last_command >= cmd)), Some(32));
        let cmd = p.previous();
        assert_eq!(now(&wait(&p, "back", |s| s.last_command >= cmd)), Some(31));
        let cmd = p.previous();
        assert_eq!(now(&wait(&p, "start", |s| s.last_command >= cmd)), Some(31));
        let cmd = p.shuffle(Shuffle::Albums, View::Library);
        let s = wait(&p, "shuffled", |s| s.last_command >= cmd);
        let later = s.queue[2].clone();
        let cmd = p.skip_to(later.block, later.index);
        let s = wait(&p, "skipped", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), now(&s)), (vec![31, 32], Some(32)));
        // A place no longer queued: nothing.
        let cmd = p.skip_to(999, 0);
        assert_eq!(
            now(&wait(&p, "nothing", |s| s.last_command >= cmd)),
            Some(32)
        );
    }

    #[test]
    fn the_queue_comes_back_once_the_library_is_ready() {
        let shared = Arc::new(Shared::default());
        let mut saved = Queue::default();
        saved.play(
            vec![
                NewBlock {
                    kind: BlockKind::Album(1),
                    tracks: vec![11, 12, 13],
                },
                NewBlock {
                    kind: BlockKind::Album(3),
                    tracks: vec![31, 32],
                },
            ],
            2,
        );
        *shared.saved.lock().unwrap() = Some((saved, 1500));
        // A library not scanned yet (a backup restore): nothing, and nothing saved.
        let (p, _) = player_with(&shared);
        let cmd = p.seek_to(0);
        assert_eq!(
            ids(&wait(&p, "started", |s| s.last_command >= cmd)),
            Vec::<i64>::new()
        );
        assert_eq!(shared.saves.load(Ordering::SeqCst), 0);
        // Scanned: restored at its place, paused (idle until played).
        shared.ready.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        let s = wait(&p, "restored", |s| s.last_command >= cmd);
        assert_eq!(
            (now(&s), s.position_ms, s.state),
            (Some(13), Some(1500), PlaybackState::Idle)
        );
        // The startup scan's regroup changed nothing queued: still there.
        let cmd = p.library_changed();
        let s = wait(&p, "renewed", |s| s.last_command >= cmd);
        assert_eq!((now(&s), s.position_ms), (Some(13), Some(1500)));
        assert_eq!(shared.saved.lock().unwrap().as_ref().unwrap().1, 1500);
        // A drag before playing: silent (nothing loaded for it), and the let-go moves the
        // restored place.
        let cmd = p.scrub_start(1500);
        let s = wait(&p, "dragging", |s| s.last_command >= cmd);
        assert!(!s.scrubbing, "{s:?}");
        let cmd = p.scrub_end(Some(1700));
        let s = wait(&p, "let go", |s| s.last_command >= cmd);
        assert_eq!((now(&s), s.position_ms), (Some(13), Some(1700)));
        // Played: from there.
        p.play();
        let s = wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        assert!(s.position_ms.unwrap() >= 1700, "{s:?}");
        wait(&p, "album 3", |s| now(s) == Some(31));
        // Saved as it went: album 1's block is gone from it.
        let (q, _) = shared.saved.lock().unwrap().clone().unwrap();
        assert_eq!(q.current().unwrap().1, 31);
    }

    #[test]
    fn a_queue_put_in_before_the_restore_stays() {
        let shared = Arc::new(Shared::default());
        let mut saved = Queue::default();
        saved.add(vec![NewBlock {
            kind: BlockKind::Album(1),
            tracks: vec![11, 12, 13],
        }]);
        *shared.saved.lock().unwrap() = Some((saved, 0));
        let (p, _) = player_with(&shared);
        // Started (and found the library not ready) before anything is queued.
        let cmd = p.seek_to(0);
        wait(&p, "started", |s| s.last_command >= cmd);
        p.add(Source::Albums(vec![4]));
        shared.ready.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        assert_eq!(ids(&wait(&p, "kept", |s| s.last_command >= cmd)), [41]);
    }

    #[test]
    fn queued_albums_follow_a_rescan() {
        let (p, _, shared) = player();
        let cmd = p.play_albums(vec![3], Some(32));
        wait(&p, "loaded", |s| s.last_command >= cmd);
        // Track 30 added before the current one: still on 32.
        shared.regrouped.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        let s = wait(&p, "renewed", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), now(&s)), (vec![30, 31, 32], Some(32)));
        let (q, _) = shared.saved.lock().unwrap().clone().unwrap();
        assert_eq!(q.blocks()[0].tracks, [30, 31, 32]);
    }

    #[test]
    fn a_queue_emptied_by_a_rescan_stops() {
        let (p, _, shared) = player();
        p.play_albums(vec![1], None);
        p.play();
        wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        shared.emptied.store(true, Ordering::SeqCst);
        let cmd = p.library_changed();
        let s = wait(&p, "stopped", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), s.index), (vec![], None));
        assert_ne!(s.state, PlaybackState::Playing);
        // Something new plays as usual.
        shared.emptied.store(false, Ordering::SeqCst);
        let cmd = p.play_albums(vec![3], None);
        assert_eq!(now(&wait(&p, "new", |s| s.last_command >= cmd)), Some(31));
    }

    #[test]
    fn play_after_the_end_goes_on_to_what_was_added() {
        let (p, events, _) = player();
        p.play_albums(vec![4], None);
        p.play();
        wait(&p, "the end", |s| s.state == PlaybackState::Ended);
        let cmd = p.add(Source::Albums(vec![3]));
        // Not played by itself (it would sound with no audio focus).
        thread::sleep(Duration::from_millis(300));
        let s = wait(&p, "added", |s| s.last_command >= cmd);
        assert_eq!((now(&s), s.state), (Some(41), PlaybackState::Ended));
        p.play();
        wait(&p, "album 3's end", |s| {
            now(s) == Some(32) && s.state == PlaybackState::Ended
        });
        assert_eq!(heard(&events), [41, 31, 32]);
    }

    /// The snapshot's blocks as their albums (0 for a shuffle).
    fn albums(p: &Player) -> Vec<i64> {
        p.queue()
            .queue
            .blocks()
            .iter()
            .map(|b| match b.kind {
                BlockKind::Album(a) => a,
                BlockKind::Shuffle(_) | BlockKind::Playlist { .. } | BlockKind::Track => 0,
            })
            .collect()
    }

    #[test]
    fn blocks_move_next_and_leave() {
        let (p, _, _) = player();
        p.play_albums(vec![1], None);
        p.add(Source::Albums(vec![3]));
        let cmd = p.add(Source::Albums(vec![4]));
        let s = wait(&p, "queued", |s| s.last_command >= cmd);
        assert_eq!(albums(&p), [1, 3, 4]);
        let version = s.queue_version;
        assert_eq!(p.queue().version, version);
        let block = |album: i64| {
            p.queue()
                .queue
                .blocks()
                .iter()
                .find(|b| b.kind == BlockKind::Album(album))
                .unwrap()
                .id
        };
        // Album 4 next: the window follows.
        let cmd = p.move_next(vec![block(4)]);
        let s = wait(&p, "moved", |s| s.last_command >= cmd);
        assert_eq!(albums(&p), [1, 4, 3]);
        assert_eq!(ids(&s), [11, 12, 13, 41, 31, 32]);
        assert!(s.queue_version > version);
        // Nothing changed: the same version.
        let version = s.queue_version;
        let cmd = p.move_next(vec![]);
        assert_eq!(
            wait(&p, "no change", |s| s.last_command >= cmd).queue_version,
            version
        );
        // Album 4 out.
        let cmd = p.remove(vec![block(4)]);
        let s = wait(&p, "removed", |s| s.last_command >= cmd);
        assert_eq!(albums(&p), [1, 3]);
        assert_eq!(now(&s), Some(11));
        // The current block out: on at the next one's start.
        let cmd = p.remove(vec![block(1)]);
        let s = wait(&p, "current removed", |s| s.last_command >= cmd);
        assert_eq!((albums(&p), now(&s)), (vec![3], Some(31)));
        // Everything out: nothing queued, silent.
        let cmd = p.remove(vec![block(3)]);
        let s = wait(&p, "emptied", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), s.index), (vec![], None));
    }

    #[test]
    fn removing_the_current_block_plays_on() {
        let (p, _, _) = player();
        p.play_albums(vec![5, 4], None);
        p.play();
        let s = wait(&p, "playing", |s| {
            s.state == PlaybackState::Playing && now(s) == Some(51)
        });
        let current = s.queue[usize::try_from(s.index.unwrap()).unwrap()].block;
        p.remove(vec![current]);
        wait(&p, "album 4", |s| now(s) == Some(41));
        let s = wait(&p, "its end", |s| s.state == PlaybackState::Ended);
        assert_eq!(now(&s), Some(41));
    }

    #[test]
    fn removing_everything_while_playing_stays_silent() {
        let (p, _, _) = player();
        p.play_albums(vec![5], None);
        p.play();
        let s = wait(&p, "playing", |s| s.state == PlaybackState::Playing);
        let block = s.queue[0].block;
        p.remove(vec![block]);
        // Kotlin's play right after (with focus) finds nothing to play.
        let cmd = p.play();
        let s = wait(&p, "handled", |s| s.last_command >= cmd);
        assert_eq!((ids(&s), s.index), (vec![], None));
        assert_ne!(s.state, PlaybackState::Playing);
    }

    #[test]
    fn removing_the_current_block_before_one_that_wont_open_goes_silent() {
        let (p, events, _) = player();
        p.play_albums(vec![5], None);
        p.add(Source::Albums(vec![2]));
        p.play();
        let s = wait(&p, "playing", |s| {
            s.state == PlaybackState::Playing && now(s) == Some(51)
        });
        let cmd = p.remove(vec![s.queue[0].block]);
        let s = wait(&p, "removed", |s| s.last_command >= cmd);
        assert_ne!(s.state, PlaybackState::Playing);
        assert!(!events.errors.lock().unwrap().is_empty());
    }
}
