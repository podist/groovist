// SPDX-License-Identifier: MIT
//! Playback: tonearm's engine behind a control thread (PLY-1 to PLY-5).
//!
//! The thread owns the engine and the album playing. Calls from Kotlin only queue a command
//! and read the last published state, so they never block the caller (often the main
//! thread) on a stream open or a file open. The engine is made on the first album played,
//! so `App` works without an audio device. Each track plays at its own sample rate (the
//! stream reopens between tracks whose rates differ), decoded in the app, and the track
//! after the one playing is always queued in the engine so it follows without a gap.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackState {
    /// Nothing loaded.
    Idle,
    Playing,
    Paused,
    /// Wants to play but has no audio yet.
    Buffering,
    /// The album played to its end.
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

/// A track of the album playing, as the notification and lock screen show it (SYS-1).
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

/// What Kotlin shows and hands to Media3.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlayerState {
    pub state: PlaybackState,
    /// The album playing, in play order; empty before anything has played.
    pub queue: Vec<QueueTrack>,
    /// The track heard, or loaded and about to be.
    pub index: Option<u32>,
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
}

impl PlayerState {
    const IDLE: Self = Self {
        state: PlaybackState::Idle,
        queue: Vec::new(),
        index: None,
        position_ms: None,
        duration_ms: None,
        audio_session_id: None,
        last_command: 0,
        underruns: 0,
        xruns: 0,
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

/// An album's tracks in play order.
pub type AlbumTracks = Box<dyn Fn(i64) -> Result<Vec<QueueTrack>, String> + Send>;
/// Opens a track for decoding.
pub type OpenTrack = Box<dyn Fn(i64) -> Result<Box<dyn Decoder>, String> + Send>;
pub type SinkFactory = Box<dyn Fn() -> Box<dyn Sink> + Send>;

/// What the player needs from the app; both run on the control thread.
pub struct Library {
    pub album: AlbumTracks,
    pub open: OpenTrack,
}

/// Command number for the control thread's own messages: they answer no caller.
const INTERNAL: u64 = 0;

#[derive(Clone, Copy)]
enum Command {
    /// Play album `album` from track `track` (its first if `None` or not on it).
    PlayAlbum {
        album: i64,
        track: Option<i64>,
    },
    Play,
    Pause,
    SeekTo(u64),
    Next,
    Previous,
    /// The track at this index of the queue.
    SkipTo(u32),
    /// `Player` was dropped.
    Shutdown,
}

/// The handle `App` holds. Dropping it stops the control thread without waiting for it.
pub struct Player {
    /// The queue and the last number given out, under one lock so numbers follow queue order.
    commands: Mutex<(u64, Sender<(u64, Command)>)>,
    state: Arc<Mutex<PlayerState>>,
}

impl Player {
    /// Starts the control thread.
    ///
    /// # Errors
    /// If the thread can't be spawned.
    pub fn start(
        library: Library,
        make_sink: SinkFactory,
        events: Arc<dyn PlayerEvents>,
    ) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(PlayerState::IDLE));
        let control = Control::new(library, make_sink, events, Arc::clone(&state));
        thread::Builder::new()
            .name("groovist-player".into())
            .spawn(move || control.run(&rx))?;
        Ok(Self {
            commands: Mutex::new((0, commands)),
            state,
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

    /// Replaces the queue with album `album`, from track `track` (its first if `None`).
    /// Playback state is unchanged: [`Player::play`] starts it.
    pub fn play_album(&self, album: i64, track: Option<i64>) -> u64 {
        self.send(Command::PlayAlbum { album, track })
    }

    pub fn play(&self) -> u64 {
        self.send(Command::Play)
    }

    pub fn pause(&self) -> u64 {
        self.send(Command::Pause)
    }

    pub fn seek_to(&self, ms: u64) -> u64 {
        self.send(Command::SeekTo(ms))
    }

    /// The next track of the album; nothing at its last.
    pub fn next(&self) -> u64 {
        self.send(Command::Next)
    }

    /// The track before, or this one's start if it has played a few seconds (or is first).
    pub fn previous(&self) -> u64 {
        self.send(Command::Previous)
    }

    pub fn skip_to(&self, index: u32) -> u64 {
        self.send(Command::SkipTo(index))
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

/// What an engine entry is: a track of the queue, opened.
struct Entry {
    index: usize,
    start_ms: u64,
    duration_ms: Option<u64>,
}

/// The control thread's state.
struct Control {
    library: Library,
    make_sink: SinkFactory,
    events: Arc<dyn PlayerEvents>,
    state: Arc<Mutex<PlayerState>>,
    last_sent: Option<PlayerState>,
    last_command: u64,
    engine: Option<Engine>,
    queue: Vec<QueueTrack>,
    /// Every entry the engine may still hold.
    entries: HashMap<Key, Entry>,
    next_key: Key,
    /// The engine's current entry as last seen, and the entry queued after it (or `None`:
    /// nothing follows).
    current: Option<Key>,
    queued: Option<(Key, Option<Key>)>,
}

impl Control {
    fn new(
        library: Library,
        make_sink: SinkFactory,
        events: Arc<dyn PlayerEvents>,
        state: Arc<Mutex<PlayerState>>,
    ) -> Self {
        Self {
            library,
            make_sink,
            events,
            state,
            last_sent: None,
            last_command: 0,
            engine: None,
            queue: Vec::new(),
            entries: HashMap::new(),
            next_key: 0,
            current: None,
            queued: None,
        }
    }

    fn run(mut self, rx: &Receiver<(u64, Command)>) {
        let mut next_tick = Instant::now();
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                // The engine stops here, off the caller's thread.
                Ok((_, Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => return,
                Ok((number, command)) => {
                    self.handle(command);
                    if number != INTERNAL {
                        self.last_command = number;
                    }
                    // Every call gets an answer at once, and the tick rate follows the state.
                    let active = self.publish(true);
                    next_tick = next_tick.min(Instant::now() + tick(active));
                }
                Err(RecvTimeoutError::Timeout) => {
                    let active = self.publish(false);
                    next_tick = Instant::now() + tick(active);
                }
            }
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::PlayAlbum { album, track } => self.play_album(album, track),
            Command::Play => {
                if let Some(e) = self.engine.as_mut() {
                    e.play();
                }
            }
            Command::Pause => {
                if let Some(e) = self.engine.as_mut() {
                    e.pause();
                }
            }
            Command::SeekTo(ms) => {
                if let Some(e) = self.engine.as_mut() {
                    e.seek(ms);
                }
            }
            Command::Next => {
                if let Some(i) = self.index()
                    && i + 1 < self.queue.len()
                {
                    self.load_from(i + 1);
                }
            }
            Command::Previous => self.previous(),
            Command::SkipTo(index) => {
                if let Ok(i) = usize::try_from(index)
                    && i < self.queue.len()
                {
                    self.load_from(i);
                }
            }
            Command::Shutdown => {}
        }
    }

    fn play_album(&mut self, album: i64, track: Option<i64>) {
        match (self.library.album)(album) {
            Ok(tracks) if !tracks.is_empty() => {
                let start = track
                    .and_then(|t| tracks.iter().position(|q| q.id == t))
                    .unwrap_or(0);
                self.queue = tracks;
                self.load_from(start);
            }
            Ok(_) => self.error(format!("album {album} has no tracks")),
            Err(e) => self.error(e),
        }
    }

    fn previous(&mut self) {
        let Some(i) = self.index() else {
            return;
        };
        let heard = self
            .engine
            .as_mut()
            .and_then(|e| e.update().position)
            .filter(|p| Some(p.source) == self.current)
            .map_or(0, |p| p.ms);
        if i == 0 || heard > RESTART_AFTER_MS {
            if let Some(e) = self.engine.as_mut() {
                e.seek(0);
            }
        } else {
            self.load_from(i - 1);
        }
    }

    /// The queue index of the current entry.
    fn index(&self) -> Option<usize> {
        self.current
            .and_then(|k| self.entries.get(&k))
            .map(|e| e.index)
    }

    fn error(&self, message: String) {
        notify(|| self.events.playback_error(message));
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

    /// Opens the first track from `from` on that opens (each failure reported), as an
    /// entry. `None` if none does.
    fn open_from(&mut self, from: usize) -> Option<(Key, Item)> {
        for index in from..self.queue.len() {
            match (self.library.open)(self.queue[index].id) {
                Ok(decoder) => {
                    self.next_key += 1;
                    let key = self.next_key;
                    self.entries.insert(
                        key,
                        Entry {
                            index,
                            start_ms: 0,
                            duration_ms: decoder.duration_ms(),
                        },
                    );
                    let item = Item {
                        id: key,
                        decoder,
                        start_ms: 0,
                    };
                    return Some((key, item));
                }
                Err(e) => self.error(format!("{}: {e}", self.queue[index].title)),
            }
        }
        None
    }

    /// Makes the queue's track `from` current (or the first after it that opens), keeping
    /// the playback state, and queues what follows it.
    fn load_from(&mut self, from: usize) {
        if self.engine().is_none() {
            return;
        }
        self.entries.clear();
        self.current = None;
        self.queued = None;
        let Some((key, item)) = self.open_from(from) else {
            // Nothing left that plays: stop.
            if let Some(e) = self.engine.as_mut() {
                e.pause();
            }
            return;
        };
        if let Some(e) = self.engine.as_mut() {
            e.set_current(item);
        }
        self.current = Some(key);
        self.queue_after(key);
    }

    /// Queues the track after entry `after` in the engine, to follow it without a gap; or
    /// nothing, at the album's end.
    fn queue_after(&mut self, after: Key) {
        let Some(index) = self.entries.get(&after).map(|e| e.index) else {
            return;
        };
        let next = self.open_from(index + 1);
        let key = next.as_ref().map(|(k, _)| *k);
        if let Some(e) = self.engine.as_mut() {
            e.set_next(after, next.map(|(_, item)| item));
        }
        self.queued = Some((after, key));
    }

    /// Follows the engine: a new current entry queues what follows it; a failed one is
    /// reported and skipped.
    fn follow(&mut self) -> Option<Status> {
        let engine = self.engine.as_mut()?;
        let status = engine.update();
        let events = engine.take_events();
        for event in events {
            if let EngineEvent::Failed { id, error, .. } = event
                && let Some(entry) = self.entries.get(&id)
            {
                let index = entry.index;
                self.error(format!("{}: {error}", self.queue[index].title));
                // The one playing failed: on to the next. One queued is re-queued below.
                if Some(id) == status.current {
                    self.load_from(index + 1);
                    return self.engine.as_mut().map(Engine::update);
                }
                if self.queued.is_some_and(|(_, next)| next == Some(id)) {
                    self.entries.remove(&id);
                    self.queued = None;
                }
            }
        }
        // Moved on by itself to the entry queued. (Until the engine has taken a new
        // current entry it may still report the one before, no longer held: ignored.)
        if let Some(now) = status.current
            && self.current != Some(now)
            && self.entries.contains_key(&now)
        {
            self.current = Some(now);
            self.entries.retain(|k, _| *k == now);
        }
        if let Some(current) = self.current
            && self.queued.is_none_or(|(after, _)| after != current)
        {
            self.queue_after(current);
        }
        Some(status)
    }

    /// Builds the state from the engine's and publishes it if it changed (or `always`).
    /// Returns whether playback is active (for the tick rate).
    fn publish(&mut self, always: bool) -> bool {
        let status = self.follow();
        let entry = self.current.and_then(|k| self.entries.get(&k));
        let index = entry.and_then(|e| u32::try_from(e.index).ok());
        let position_ms = entry.map(|e| {
            status
                .and_then(|s| s.position)
                .filter(|p| Some(p.source) == self.current)
                .map_or(e.start_ms, |p| p.ms)
        });
        let duration_ms = entry.and_then(|e| {
            e.duration_ms
                .or_else(|| self.queue.get(e.index).map(|q| q.duration_ms))
        });
        let state = PlayerState {
            state: status.map_or(PlaybackState::Idle, |s| s.state.into()),
            queue: self.queue.clone(),
            index,
            position_ms,
            duration_ms,
            audio_session_id: self.engine.as_ref().and_then(|e| e.sink_info().session_id),
            last_command: self.last_command,
            underruns: status.map_or(0, |s| s.underruns),
            xruns: status.map_or(0, |s| s.xruns),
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

fn tick(active: bool) -> Duration {
    if active { TICK_ACTIVE } else { TICK_IDLE }
}
