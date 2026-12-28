# Album player development roadmap

Dec 20, 2026 · @Zach

## Approach

The app is built in eight milestones, each ending in an installable APK used daily on a real phone, with 1.0 after M7. The milestones are in dependency order and deliberately undated; add dates once M0 shows the pace.

- **Offline first.** M0 to M5 make a complete offline player, Android Auto included. The network code arrives only in M6, behind the privacy rules, so the offline build is real from day one.
- **Short design rounds.** Each milestone with visible changes gets several short review rounds on the phone, in daylight and in the car, as podist’s did. Record each decision with its reason in the design notes.
- **APK after every visible change.** Judge on the phone, not in previews.
- **Requirement IDs.** Each milestone lists the requirement IDs it closes; a milestone is done when its exit criteria pass.

```mermaid
flowchart LR
    subgraph offline["Offline player: no network code"]
        M0["M0 Foundations"] --> M1["M1 Library"] --> M2["M2 Playback"] --> M3["M3 Queue and now playing"] --> M4["M4 Playlists and backup"] --> M5["M5 Android Auto"]
    end
    subgraph online["Network arrives, opt-in and behind the privacy rules"]
        M6["M6 Metadata tools"] --> M7["M7 Artist info"]
    end
    M5 --> M6
    M7 --> R{"1.0: every Must passes, 4 weeks of daily use"}
    R --> L["After 1.0: bit-perfect USB, DSD, MQA, more formats, AcoustID"]
```

M0 to M5 produce a complete offline player with Android Auto; M6 and M7 add the opt-in online features; 1.0 ships when every Must passes after four weeks of daily use.

## M0 Foundations

M0 sets up the project, the theme and the library database, so every later milestone builds on settled decisions.

- Move podist’s MIT audio crates into their own repository, tonearm (`tonearm`, `tonearm-aaudio`, `tonearm-cpal`), switch podist to depend on it, and use it here. Done 2026-12-20; podist switched to it 2026-12-21.
- Project skeleton: Kotlin shell, Rust core with UniFFI bindings, CI building the APK, the no-INTERNET build flavour, minimum Android 12 (API 31). Done 2026-12-20: flavours `standard` and `offline` (application ID `io.github.groovist.app.offline`, no INTERNET permission, so its process isn’t in Android’s `inet` group and the kernel refuses its sockets).
- Policy checks in CI from the first commit: `cargo deny` licence and source rules (MIT by default, GPL-3.0 only where a copyleft dependency requires it), no Google Play services, and no analytics, crash-reporting, advertising or attribution SDKs. Done 2026-12-20: `cargo deny`, and `scripts/check-android-deps.sh`, which fails on a known Play services or tracking group and on any Maven group not on its reviewed allowlist.
- Crash details captured on the phone (Rust panics and JVM exceptions), with an export to a file. Capture done 2026-12-20: reports in the no-backup directory (kept out of backups), the newest 20 kept; the export text and clearing are in the core. Export and clear done 2026-12-21: settings → crash reports saves every report to a text file the user picks through the system file picker, and clears them.
- Start groovist’s own theme and components from a copy of podist’s (palette, type, spacing, motion, pivot, action, tilt, list picker), relicensed MIT. They diverge from here; nothing is shared. Done 2026-12-20: `Theme.kt`, `Pivot.kt`, `Components.kt` (action, line field, list picker) and Selawik 1.01, with the library pivot as an empty shell.
- Database schema: folders, tracks with relative-path and content-hash keys, albums, artists, overlay edits, playlists, queue, settings. Done 2026-12-20: `userdata.db` and `library.db` (design notes, “Storage”).
- Backup rules: what is backed up, what is excluded, checkpointing before backup. Done 2026-12-20: `userdata.db` only, kept in rollback-journal mode so the file always holds every committed write and needs no checkpoint.
- A test library: FLAC and WAV at 16/24/32 bits and 44.1 to 384 kHz, every other 1.0 format, multi-disc, compilations, reissues, untagged and badly tagged albums, laid out in several folder organisations (artist/album, flat, mixed). The user provides it. First part provided 2026-12-20 (`~/Music/Small Library`): 111 FLAC (16 and 24-bit, 44.1 and 48 kHz) and 58 MP3 in mixed layouts: loose tracks in artist folders, artist/album, a nested discography (its copy of one album is an empty folder, so there is no duplicate edition yet), some badly tagged files (2 singles with no album tag, 50 files with no album artist (13 FLAC, 37 MP3), 3 with no track number), plus zip, cue, log, m3u and Thumbs.db files the scanner must skip. Still missing: WAV, AIFF, ALAC, AAC, Vorbis, Opus, 32-bit and rates above 48 kHz, multi-disc albums (no disc tags beyond 1/1), compilations, a duplicate edition.

**Exit criteria**

- [x] The APK installs and shows the pivot shell in groovist’s theme. (Emulators, API 31 and 37, 2026-12-20.)
- [x] The schema round-trips through a backup and restore with `bmgr`. (Emulator, API 37, 2026-12-20: about 70 KB backed up, including a write made while the app was in the background; after uninstall and reinstall `userdata.db` came back, `library.db` was rebuilt empty.)
- [x] The no-INTERNET flavour can’t reach the network. (Emulator, API 37, 2026-12-20: its process is not in Android’s `inet` group (3003), so the kernel refuses its sockets; the standard flavour’s is. The user accepted this in place of a network capture for M0; M6 and 1.0 still have their captures.)
- [x] CI fails on a disallowed licence, a Play services dependency or a tracking SDK. (Checked locally 2026-12-20 with a GPL crate licence, Play services, Sentry and an unknown group; the same scripts run in CI.)

Closes: PRV-1, PRV-8, PRV-9, OSS-2, PLT-1. Checked again for 1.0.

## M1 Library and browsing

M1 turns the user’s folders into a browsable album-first library, with no playback yet.

- Folder picking, scanning with lofty, incremental rescans, grouping (albums, multi-disc, compilations, artists), chronological sort keys, release types, artwork and artist images from local files. Folder picking, scanning with lofty and incremental rescans done 2026-12-21: settings → library adds and removes folders and rescans; every file in the test library reads (111 FLAC, 58 MP3), and a rescan with nothing changed takes under 2.5 s on the emulator. The content hash (LIB-4) done 2026-12-21: every file gets one as it's read, the 169 test files give 169 distinct hashes, and reading stays about 2 ms a file; rematching by it comes with backup (M4). Grouping done 2026-12-21: albums, editions, multi-disc, compilations, album artists, sort names, sort dates and release types are rebuilt from the tags after every scan (files with no album and no artist, hidden by default, added 2026-12-21 after the user's first scan of their phone, LIB-15); the test library groups into 21 albums and 11 artists, checked by hand. Artwork from local files done 2026-12-21: embedded covers and `cover`/`folder`/`front` images become 512 px thumbnails during the scan, and `artist` images go to their artist; 20 of the test library's 21 albums get a cover (Kintsugi from an image named after the album; The Story So Far has no image and gets the placeholder, still to build with the grid), 28 thumbnails take 1.8 MB, and reading cover art takes a file from about 2 to 3 ms.
- The `albums` staggered grid with edge light and bevel (reflections replaced in design round 2), the year · A–Z · artist sorts with their headers, and the jump lists. Grid, sorts, headers and the no-cover placeholder done 2026-12-21 (starting values for the design round; the list head's shuffles wait for playback); opening an album and the jump lists done 2026-12-21.
- The `artists` list with images and “N albums”, the letter jump list, and the artist page with release-type sections. List, images, artist page with its sections, order toggle, offline `about` and the letter jump list done 2026-12-21.
- The album page, the list head with the order toggle, and the `search` button. Album page done 2026-12-21 (art, facts, format line, tracks with disc headers; the artist line opens the artist; its actions wait for their milestones); `search` done 2026-12-21.
- Accessibility from the first screen: TalkBack labels, 48 dp targets, sp text at the largest font size, and “remove animations”. Every later milestone’s screens must meet them too. Checked 2026-12-21 on the emulator (API 31) on every M1 screen: every clickable element has a label (its own or merged from its text) and is at least 48 dp; the list head and the album page's track numbers were fixed to hold font scale 2.0 (Android 14's largest) without clipping; every animation goes through "remove animations". Compose scales text above about 24 sp less than smaller text at large font sizes (nonlinear font scaling), so headers barely grow; that is Android's intended behaviour. TalkBack itself is on the physical-device checklist: the emulator image has no TalkBack.
- Design rounds on the grid offset, reflection and edge light values, and where the `search` button sits. Round 1 done 2026-12-21: bigger section headers, the sort reduced to the current one on the right, bigger covers on artist pages, settings as a bottom-left cog, `search` to sit top left (done with search). Round 2 done 2026-12-21: covers in the grid and lists get an edge light and bevel instead of a reflection, which stays on the album page.

Closes: LIB-1 to LIB-16, BRW-1 to BRW-8, BRW-11, ACC-1 to ACC-5, PRF-1 to PRF-3.

**Exit criteria**

- [ ] The full test library and the user’s own library group correctly in every folder layout, with every known edge case checked.
- [ ] The scan and scroll targets are met, or the targets are revised with a reason. Measured 2026-12-21 on the emulator (API 31, release build) with libraries from `scripts/perf-library.py` (one second of silent FLAC per track, ten tracks an album, half the covers embedded): the first scan of 10,000 tracks takes 36 s (1.9 s listing, 34.4 s reading, 0.15 s grouping), down from 103 s once each stored track stopped waiting on the disk (`synchronous = NORMAL` on the WAL library); a rescan with nothing changed takes 1.8 s. With 50,000 tracks, cold start to a usable grid (Android's "Fully drawn", reported once the grid has its albums) takes 0.57 to 0.82 s over five runs. Scan phases go to logcat under the tag `groovist`. The 50,000-track first scan takes 7.4 min, 7.9 ms a file against 3.4 ms at 10,000; storing alone stays linear (0.1 ms a track up to 50,000 on the host), so the slowdown is on the device's side of reading; no target covers it. Still open: the emulator can't judge scrolling (it renders without a GPU; it does show no slow UI-thread frames and no slow bitmap uploads while flinging the 50,000-track grid), and the scan times need confirming on a real phone: both are on the physical-device checklist.
- [x] The grid look is signed off on a real phone in daylight. Signed off by the user 2026-12-26.

## M2 Playback engine

M2 builds the Rust playback engine and proves full-fidelity, gapless playback on FLAC and WAV first, then the other formats.

- Decoders in the Rust core: FLAC and WAV first, then AIFF, ALAC, MP3, AAC, Vorbis and Opus. Choose per codec between Rust decoders and FFmpeg (LGPL) and record why. Chosen 2026-12-21: Rust decoders for every format, no FFmpeg (decisions table). A bake-off on 30 s clips against libopus and ffmpeg: rusty_aac within float rounding (about 134 dB SNR) on AAC-LC, HE-AAC v1 and v2, where symphonia's AAC fails on HE-AAC; ruopus bit-exact on SILK and 83 to 88 dB on CELT, 420 to 650 times real time. Built in tonearm (its `music` feature), with gapless trimming of Opus's pre-skip and AAC's priming and padding (the MP4 edit list, else iTunSMPB).
- Output to Android in float or 32-bit integer at the file’s rate; detect what the device accepts. Done 2026-12-21 in float (decisions table): each track opens the stream at its own rate, a rate the device refuses is resampled to and not asked again, and an album at one rate stays on one stream. The emulator plays a 44.1 kHz FLAC as a float track at 44,100 Hz with the music content type.
- Gapless playback with encoder delay and padding trimmed, and sample-rate changes prepared before the boundary.
- ReplayGain modes and preamp; audio focus; the media session with notification and lock screen. ReplayGain done 2026-12-21: settings → playback picks the mode and preamp, read from every format's tags (tested on FLAC, MP3, MP4, Vorbis and Opus), with peaks holding the gain under clipping; until the block queue (M3), everything plays as an album, so smart means album gain. The system equalizer (PLY-7) done 2026-12-21: settings → playback opens it on the player's audio session when the phone has one (MusicFX on the emulator). The media session, notification and lock screen, and audio focus done 2026-12-21: tapping a track plays its album from it, the art plays it from the start, and the playing title shows in the accent; the Media3 session mirrors the Rust player's queue, so next, previous, play and pause work from the notification and media keys (checked on the emulator); a call or another app pauses, a notification ducks (the system does it), unplugged headphones pause, and the system equalizer is told the audio session. `next album` waits for the block queue (M3); the cover is the 512 px thumbnail.
- The format line and the details view’s file and signal path groups. Done 2026-12-21: the album page's format line opens the album's formats (DET-3's summary and exceptions, pulled forward) and its tracks, each opening its file details (DET-1); while a track plays, the signal path sits on top (DET-4, DET-5), checked on the emulator against AudioFlinger's mixer rate. tonearm reports the output device and sharing mode for it. The Bluetooth codec isn't shown: Android gives it only to system apps (LTR-8, after 1.0).

Closes: PLY-1 to PLY-8, PLY-10, DET-1, DET-4 to DET-6, SYS-1, PRF-4, PRF-5.

Checked by the user on a Pixel 8 Pro 2026-12-21: play, skipping and seeking respond at once (the emulator's 2 s was its null audio device). Signed off by the user 2026-12-22 (the device checklist): the lock screen, Bluetooth and car buttons, pausing on unplug or Bluetooth off, gapless across a live album, a sample-rate change (a short gap), AAC and Opus, ReplayGain with its test plan, and the equalizer. Still open, carried to M3 to check with the now playing view: a call, and the signal path on each output.

**Exit criteria**

- [x] Every file in the test set plays, and a bit-exact check of the decoded output matches a reference decoder. `scripts/test-set.sh` (2026-12-21) makes the set and checks it: FLAC and WAV at 16, 24 and 32 bits at every rate from 44.1 to 384 kHz, float WAV, AIFF and ALAC at 16 and 24 bits, MP3, AAC, Opus and Vorbis, each decoded as groovist plays it against ffmpeg. Every lossless file is bit-exact and every file decodes to its encoded length; the lossy ones are within 113 to 137 dB of ffmpeg (ffmpeg leaves Vorbis's end padding in; groovist follows the granule position). 32-bit FLAC is unsupported for now (the user's decision, 2026-12-22; none in their library): it fails because symphonia's FLAC decoder can't read the 33-bit side channel (it panicked; tonearm now reports the file as damaged and plays on).
- [x] Gapless playback is clean across a live album and across tracks with different sample rates, as far as the device allows (the user, 2026-12-22).
- [x] The signal path is correct on the phone speaker, wired headphones, Bluetooth and a USB audio interface (the developer’s PreSonus Studio 24c). Carried to M3. Signed off by the user 2026-12-26.

## M3 Queue, shuffles and now playing

M3 connects browsing to playback through the block queue, which makes the app usable as a daily player.

- The block queue model in the Rust core, with persistence across restarts. Model done 2026-12-22 (`core/src/queue.rs`, `queue_store.rs`): blocks of albums and song shuffles, every rule as a pure operation, built from the library (albums in track order, shuffles of the library or an artist) and saved in `userdata.db`. Albums are saved by identity with an anchor track and the current track as a `track_ref`, so a saved queue follows rescans, renames, re-tags and moved files and resumes on the same song. Song shuffles aren't saved (PLY-11, the user's choice): a restart goes on from the next album. 5,000 queued albums save in 140 ms and load in 101 ms (desktop, release build), and `userdata.db` is then 640 KB (BAK-2 wants under 5 MB). Player done 2026-12-22 (`ffi/src/player.rs`): the engine plays the queue gaplessly across blocks, albums with album gain and song shuffles with track gain (PLY-6); the queue is saved as it changes and every 10 s while playing, and restored paused when the app starts, once the library has tracks (after a backup restore, once rescanned); a regroup renews queued albums. Kotlin gets a window of the queue around the current track (25 before, 75 after), which Media3 shows; the full queue view comes with the queue screen.
- Tap-to-play rules, `play next`, `add to queue`, `next album`, and album selection actions. Done 2026-12-22: `next album` in the notification and lock screen, and in now playing's `⋮` menu; the album page's `play next` and `add to queue`, and long-press selection of albums in `albums` and on artist pages with `play`, `play next`, `add to queue` and `cancel` along the bottom (`add to playlist` comes with playlists).
- `shuffle songs` and `shuffle albums` for the library and artist views (playlists follow in M4). Done 2026-12-22: in the list heads of `albums` and the artist page.
- Now playing sheet, mini player and the queue screen. Now playing and the mini player done 2026-12-22 (ported from podist): the mini player under every screen (a tap or a swipe up opens now playing), and now playing as designed, with the signal path line; the queue done 2026-12-22, as now playing's second pivot page (`now playing · queue`): the current block expanded (its played tracks in grey, the playing one in the accent) and the later blocks collapsed; a tap on a track or a later block plays from it, and a long press selects blocks for `play next` or `remove`.
- Fine scrubbing and a toggle-able waveform in now playing, for studying a passage (PLY-12, PLY-13). Fine scrubbing done 2026-12-22: sliding down from the seek bar slows it to half, a fifth, then a twentieth (finer and in shorter steps since 2026-12-28), the speed shown above the bar and the times following. The waveform done 2026-12-22: `show waveform` in `⋮` draws the track's loudness, decoded in Rust (`core/src/waveform.rs`), in place of the seek line.
- Follow-up (the user's idea, 2026-12-23; started 2026-12-27): fine scrubbing should show and sound more. With the waveform shown, each finer step zooms it in around the play position, so the passage being studied fills the bar: done 2026-12-27, the play position held in the middle (the user's choice; under the finger since 2026-12-28, with the bar's ends scrolling on while zoomed, and either direction from the bar slowing it). Still to do: while scrubbing, the sound under the finger, as Reaper's scrub plays it (the user's choice, 2026-12-27): it plays as fast as the finger moves at the scrub speed, backwards for a backwards drag and silent for a still finger, the pitch moving with it like tape. Normal playback is muted meanwhile and carries on from where the finger lets go (provisional: the user left this open). Needs a tonearm hook: a scrub mode on the render side, past the 2 to 4 s ring, that reads a short decoded stretch around the position at a rate chasing the finger.
- Settings → look with the accent picker (BRW-12). Done 2026-12-22: `look` › `accent` lists Metro's six, the pick applies everywhere at once and is kept (read before the first frame, so it never flashes magenta). Stretch: album and artist pages take their accent from the artwork (BRW-13). Done 2026-12-22: `accent from artwork` in look (off by default) gives album pages their cover's accent and artist pages their newest album's (`core/src/accent.rs`).

Closes: BRW-9, BRW-10, BRW-12, BRW-13 (stretch), QUE-1 to QUE-3, QUE-5 to QUE-9 (library and artist views), PLY-9, PLY-11 to PLY-13.

**Exit criteria**

- [x] A scripted test covers every queue rule, including a shuffle replacing the whole queue and a tap replacing only the current block (`queue::tests`, 2026-12-22: tap, several albums, play next, add, both shuffles, a block ending, next, previous, next album, skip, remove, move next, restore).
- [ ] A week of daily listening on the developer’s phone with no queue surprises.
- [ ] M2's open device checks, with the now playing view (the device checklist): a call, and the signal path on every output. The signal path was signed off on 2026-12-26; the call is still open.

## M4 Playlists, backup and restore

M4 adds playlists and makes sure everything the user creates survives a reinstall or a new phone.

- Playlists with album and track entries: create, rename, delete, add, reorder, remove, missing-file handling. Model done 2026-12-22 (`core/src/playlist.rs`): entries stored as the queue stores albums (identity and an anchor track) or as a `track_ref`, so they follow rescans and moved files; missing ones stay, marked, until removed; `move up`/`move down` of a selection; the list's mosaic covers and lengths. Screens done 2026-12-22: the `playlists` page (mosaic, name, “N items · length”, `new playlist`), the playlist page and `add to playlist` from albums, selections and tracks.
- `play`, `shuffle songs` and `shuffle albums` on playlists. Player done 2026-12-22: `play`, `play next`, `add to queue` and both shuffles on a playlist, saved with the queue; the queue screen labels its block `playlist`.
- Backup and device-to-device transfer of user data; the restore screen that asks for folders again; rematching by path, then content hash; the match report. Done 2026-12-22 (`core/src/restore.rs`, `Setup.kt`): only `userdata.db` is backed up, and its rollback journal keeps the file consistent between commits (BAK-3); 500 playlists of 30 tracks plus 2,000 edits measure 4.6 MB (BAK-2, a test); passed with `bmgr` on the emulator: backup, uninstall, reinstall, restore, re-pick, then every playlist entry found and the queue back at its place.
- Export and import of library data to a file. Done 2026-12-22 (`core/src/restore.rs`, settings → library): the export is a copy of `userdata.db`; the import replaces playlists, edits and settings, then rematches as after a restore.

Closes: PLS-1 to PLS-4, QUE-4, QUE-5 and QUE-6 (playlists), BAK-1 to BAK-7.

**Exit criteria**

- [x] Backup, uninstall, reinstall and restore with `bmgr` bring back every playlist and edit, with a correct match report. (Emulator 2026-12-22; edits have no screen until M6, so they're covered by tests only.)
- [x] The same passes after moving the music folder to a different location. (Emulator 2026-12-22: `Music/` to `Download/`, every entry found by hash.)
- [x] Export from one install and import into a fresh one reproduce the library data. (Emulator 2026-12-22: export, clear the app's data, pick the folder, import; the playlist and ReplayGain mode came back, 1 of 1 entry found.)

## M5 Android Auto

M5 brings the full library and the block queue to the car, which completes the offline player.

- [x] The browse tree with `albums`, `artists`, `playlists` and `queue` tabs, album grids, subtitles and artwork (JVM-tested; the emulator has no Google Play services, so the DHU check is the user's).
- [x] Playable and browsable albums and playlists under the same queue rules.
- [x] Custom commands, search that always answers, and rebuilding items from media IDs.
- [x] Setup help for builds not installed from the Play Store (settings › android auto, shown when Android Auto is installed).
- [x] SYS-2: the launcher icon is a record with a tonearm, on black, whatever the accent (a placeholder ring until 2026-12-26; the source drawing is in `docs/icon/`).

Closes: AUT-1 to AUT-9, SYS-2.

**Exit criteria**

- [x] Every browse level, command and search case passes in the Desktop Head Unit (screenshots only there). Signed off by the user 2026-12-26.
- [x] A week of drives in a real car with no titles missing from the notification and no queue disagreement between car and phone. Signed off by the user 2026-12-26.

## M6 Metadata tools

M6 lets the user fix their library on the phone, and brings in the network layer under the privacy rules for the first time.

- Tag editing for tracks and whole albums, stored in the library with originals kept, and revert. Done 2026-12-23 (`core/src/edit.rs`, `Tags.kt`): `library.tag` holds the values in effect and `library.file_tag` the file's own for edited fields; every regroup lays the edits over the scan, so rescans, restores and imports keep them.
- The write-to-files setting: write permission, saving the old tag block, writing with lofty, re-reading to check, and restoring on failure. Done 2026-12-23 (`core/src/write.rs`): the whole file is copied aside while it's written; reverts write the old values back for 30 days.
- The details view’s tag, MusicBrainz and ReplayGain groups, with where each value comes from; album format summaries. Done 2026-12-23 for tracks and albums (an album's fields across its tracks).
- Library health with its issue groups and fixes. Done 2026-12-23 (`core/src/health.rs`, `Health.kt`): six issues with counts, albums opening their pages, merges by tag edits; `update album info` joins when it's built.
- Settings → about with the licence of every dependency, generated from the build. Moved to the very end of 1.0 (the user's call, 2026-12-23), so it lists every dependency added before it. Done 2026-12-24 (`Licences.kt`): the bindings module's `rustLicences` task lists every crate `cargo tree` links into the library on each ABI, with the licence files it ships (upstream's, vendored in `android/third_party/crate-licences`, for the five that ship none, and the Rust standard library's), and the app's `androidLicences` task every Maven library with its POM's licence; the build fails on a licence it doesn't know or has no text for. Settings › about › licences shows the data sources, the typeface and the libraries; a tap shows the licence text.
- The network layer: settings → online with per-feature switches, the host allowlist, the User-Agent and one-per-second limit for MusicBrainz, caching, the request log and the proxy setting. Done 2026-12-23 (`core/src/net.rs`, `ffi/src/net.rs`, the standard flavour's `Network.kt`, `Online.kt`).
- `update album info` against MusicBrainz, and Cover Art Archive covers for matched albums. Done 2026-12-23 (`core/src/musicbrainz.rs`, `ffi/src/fix.rs`, `Fix.kt`); covers are edits (`~COVER`), written as the front cover.
- `update all album info` in settings › online: every album with a gap looked up in the background into a review list (the user's request, 2026-12-23). Done 2026-12-23 (`ffi/src/fix_all.rs`, `FixAll.kt`). Its progress notification, from a foreground service that keeps the app alive while it runs (the user's call, 2026-12-24): `FixAllService.kt`, standard flavour only.

Closes: MET-1 to MET-7, DET-2, DET-3, HLT-1, HLT-2, PRV-2 to PRV-7, ONL-1 to ONL-4, OSS-1.

**Exit criteria**

- [x] Tag writes on every 1.0 format pass a write, re-read and revert cycle on copies of the test set, and a forced failure restores the original. (2026-12-23: one file of each format in the unit tests, and all 177 files of a copy of the test library, whose audio decodes the same afterwards; values that don't read back put the file back byte for byte. On the emulator, a FLAC took a genre and its revert through the document provider.)
- [x] With online off, a network capture over a full test pass shows no requests; with it on, every request appears in the log. (2026-12-23, emulator: the app's sockets, sampled every second from `/proc/net` by its uid, over a pass with online off (browsing, `update album info` twice, playback, a rescan, library health): none, and the request log unchanged; `update all album info` isn't offered. With it on, each lookup added its requests to the log and the app's one connection went to the host they name. The only network code is the standard flavour's `Network.kt`, reached only through `App::get`, which logs every request; netstats was no witness, as it didn't count even the logged lookups.)
- [x] `update album info` matches at least 9 of 10 albums from a sample of the user’s own library (target). (2026-12-23: 50 of the user's 54 albums match surely, all of those MusicBrainz has; the other four aren't in it (The Danger O's, Heaven's Gate 3-16) or are partial (two August Burns Red albums of one and two tracks). The user then updated the whole library.)

## M7 Artist info

M7 fills the artist `about` page with opt-in online info: bio, image and official links (related and similar artists dropped, the user's choice, 2026-12-24).

- Bio from Wikipedia via MusicBrainz and Wikidata, with CC BY-SA attribution. Done 2026-12-24 (`core/src/artist_info.rs`, `ffi/src/artist_info.rs`, `ArtistAbout.kt`).
- Artist images from the Wikidata image on Commons, with credit, after any local `artist.jpg`. Done 2026-12-24: on the `about` page, and in the `artists` list once its `about` has found one (kept by artist name in `library.artist_photo`, forgotten when artist photos go off).
- Official links from MusicBrainz URL relationships and Wikidata, each showing its domain, filtered through the reseller blocklist, opening in the browser. Done 2026-12-24.
- `tour dates` as a link to the ticketing page, when there is one. Done 2026-12-24.

Closes: ONL-5, ONL-7 to ONL-10, OSS-3.

**Exit criteria**

- [ ] For 20 artists from the user’s library, every shown link goes to the artist’s own site or official store, checked by hand.
- [x] With artist info off, the `about` page shows only library facts and makes no request. Checked on the emulator 2026-12-26: Death Cab For Cutie's `about` showed its album count, year and length only; no new entry in the request log and no new connection from the app's uid in `/proc/net` over 25 s.

## Lyrics

Added to 1.0 on 2026-12-25 (the user's choice): lyrics in now playing, the file's own or LRCLIB's.

- The file's own lyrics: the embedded lyrics tag, and `.lrc` files beside songs read by the scan; LRC parsing (timestamps, offsets, several stamps on a line).
- LRCLIB lookups behind a `lyrics` switch in settings › online, asked when lyrics are shown, cached (a "no lyrics" answer too) until `search again`.
- `show lyrics` in now playing's `⋮`: the lyrics in place of the art, synced ones following the song.

Closes: PLY-14, ONL-11.

**Exit criteria**

- [x] Embedded, `.lrc` and LRCLIB lyrics each show on the emulator, synced ones following the song. Checked 2026-12-26: Riley!'s embedded unsynced lyrics; a made-up synced `.lrc` beside a song with no lyrics tag, the lit line moving every 4 s with the song; LRCLIB's synced lyrics for Third Eye Blind's "Shipboard Cook", following the song.
- [x] With lyrics lookups off, showing lyrics makes no request; with them on, a song is asked about once, and the request is in the log. Checked 2026-12-26: with lookups off, "Shipboard Cook" showed "no lyrics in this file" with no log entry and no connection over 40 s; with them on, one `lrclib.net` request appeared, and hiding and showing the lyrics again added none.

## 1.0 release criteria

1.0 ships when every Must requirement passes and the app has carried a month of daily use without a regression.

- [ ] Every Must requirement passes; any Should that slipped is listed in the release notes for 1.1. Audit so far (2026-12-26, emulator and code): PRV-1 and OSS-2 (the release runtime classpath is AndroidX, Media3, Guava, JNA and Kotlin only), PRV-4 and ONL-2 (requests carry only the User-Agent; no cookies or cache), PLT-1 (min 31, target 37), PLY-4 (details show 32-bit float at the file's rate), ACC-3 (sizes in sp; layouts hold at font scale 1.3, Android 12's largest; numbers now stay on a line with their units), ACC-4 (with animations removed, the pivot follows the finger and an album opens in one frame), ACC-5 (tiles read "title, artist · year" in grid order; whether TalkBack speaks the " · " is on the device checklist), PRV-2 on the emulator (no connection from the app over a 150 s pass with online features off; the network capture is the release criterion below).
  - Accessibility (ACC-1 to ACC-5), checked on every screen on the emulator 2026-12-24: each clickable node's label and size read from its accessibility tree, and every screen at the largest font size (1.3 on Android 12), which all held. Fixed: the four text fields had no label; the player's pivot labels, the album sort label and the `about` page's credit lines were under 48 dp. Every animation already checks "remove animations". TalkBack itself is on the device checklist.
  - Backup and restore (BAK-7): `scripts/test-backup.sh` passed on the emulator 2026-12-24 (a 0.97 MB backup; `userdata.db` back byte for byte), and after picking the folder again the report read "4 of 4 playlist entries found · 1008 of 1008 tag edits found". Still to do for the box: the user's real library on a fresh phone.
- [ ] A full test pass on at least two phones from different makers, plus the Desktop Head Unit and a real car.
- [ ] A network capture with online features off shows no traffic; the no-INTERNET build is published beside the standard one.
- [ ] Backup and restore pass on a fresh phone with the user’s real library, and `scripts/test-backup.sh` passes (BAK-7: on every release).
- [x] Licences for every dependency are listed in settings → about. (2026-12-24: 112 crates and the Rust standard library, 103 Maven libraries, the typeface and five data sources, generated by every build.)
- [ ] The name, icon and wordmark are final, and judged on a real home screen beside other apps. The icon is in (2026-12-26); still to judge on a home screen, and the wordmark is open.
- [x] Every user-visible string revised against `docs/Anti-voice.md`, starting with settings: shorter, and in no AI voice (the user's ask, 2026-12-26). Done 2026-12-26: settings, then the rest; licence and attribution lines kept as they were. New strings are held to the guide.
- [ ] Four weeks of daily use by the developer with no open playback, queue or data-loss bugs.

## After 1.0

The post-1.0 work centres on audiophile output, then broader format and metadata coverage, roughly in this order.

1. **Bit-perfect USB output (LTR-1).** Android 14’s preferred mixer attributes, as a setting that turns off app volume, ReplayGain and the equalizer while on. Build a list of tested phones and DACs, because support is optional for phone makers.
2. **DSD (LTR-2).** DSF and DFF: pass-through over bit-perfect USB where the DAC accepts it, PCM conversion otherwise.
3. **MQA pass-through (LTR-3).** Pass-through to MQA DACs only, since the decoder is closed source.
4. **More formats (LTR-4).** WavPack, APE and Musepack through FFmpeg.
5. **On-phone ReplayGain analysis (LTR-6)** for albums without ReplayGain tags.
6. **AcoustID fallback (LTR-5)** for albums `update album info` can’t match, per album and opt-in.
7. **An events list (LTR-7)** from MusicBrainz events, if their coverage proves useful. The user asked (2026-12-24) for an artist's concerts *near you, soon*; revisit if an open, keyless tour-date source appears. Checked 2026-12-24: MusicBrainz had no upcoming event for any of three artists (volunteers enter them after the fact); Bandsintown issues personal, approved keys and forbids passing its data on; Songkick and Ticketmaster need paid or commercial keys. “Near you” would also need a location, kept on the phone.
8. **A sleep timer (the user's idea, 2026-12-22).** Set on a built-up queue, it slowly lowers the volume to silence, then pauses. Not yet scheduled: when, and whether it ends after a time or at the end of a track or block, are open.
9. **Signal-path diagnostics (LTR-8), a stretch goal.** With root or adb-level access, read `dumpsys` for the Bluetooth codec and each output's true mixer rate. First test whether an app can read `dumpsys` through `su`, an adb-granted `DUMP` permission, or Shizuku, on more than one phone maker.

## Risks and open items

The biggest risks are in the playback engine and in rematching after restore; both are tested early and on real hardware.

| Risk | Where | Mitigation |
| --- | --- | --- |
| Rust decoder coverage or quality falls short for a codec | M2 | Decide per codec with bit-exact tests; FFmpeg (LGPL) is the fallback |
| Gaps at sample-rate changes vary by phone | M2 | Prepare the new stream early; document device behaviour rather than promise zero gap |
| Android reports too little about Bluetooth codecs or resampling | M2 | Show “unknown” rather than guess (DET-5) |
| Rematch after restore misses moved or retagged files | M4 | Two keys (path, content hash) and a match report listing misses |
| A tag write corrupts a file | M6 | Off by default, saved tag block, re-read check, automatic restore, tests on copies |
| MusicBrainz or ListenBrainz endpoints change or throttle | M6, M7 | Cache, honour the rate limit, hide features that fail rather than break pages |
| Community-edited links point to resellers | M7 | Domain shown on every link, reseller blocklist, hand checks before release |
| Android Auto behaviour differs from the Desktop Head Unit | M5 | Real drives before the milestone closes |

**Settled before M0:** the name (groovist), licence (MIT, GPL-3.0 only where copyleft dependencies require it), minimum Android 12, distribution (F-Droid only) and shared audio crates in their own repository. The theme starts as a copy of podist’s and is groovist’s own from then on. **Still open:** the wordmark (by 1.0); the icon is in and waits on its home-screen check.
