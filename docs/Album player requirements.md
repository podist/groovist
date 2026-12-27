# Album player requirements

Dec 20, 2026 · @Zach

## Scope and conventions

Version 1.0 is an offline, album-first player for local files on Android phones and Android Auto, with opt-in online artist and album info. The design notes describe how each requirement looks and behaves; this doc lists what 1.0 must do.

- **Must** = required for 1.0. **Should** = planned for 1.0, can slip to 1.1 without blocking the release.
- IDs are stable: a requirement that is dropped keeps its ID, marked as dropped.
- Each requirement is testable as written. Where a number is a proposed target rather than a decision, it says “target”.
- Out of scope for 1.0: streaming, network shares, tablets and foldables as a designed layout, Wear OS, scrobbling, and audio editing.

## Privacy and licensing

The app collects nothing, sends nothing without a user action, and is built only from open-source code and open data.

| ID | Requirement | Priority |
| --- | --- | --- |
| PRV-1 | The app contains no analytics, crash reporting, advertising or attribution SDK, and no code that reports usage anywhere. | Must |
| PRV-2 | With online features off (the default), the app makes no network requests at all. Verified by a network capture over a full test pass. | Must |
| PRV-3 | With an online feature on, a request is made only in response to a user action on one album or artist, or to the user starting `update all album info` in settings, which looks up the albums with gaps and nothing else (the user's request, 2026-12-23). Showing lyrics in now playing counts as an action on the song playing, and on each song that plays while they stay shown (PLY-14, the user's choice, 2026-12-25). No other background or batch lookups. | Must |
| PRV-4 | Requests carry no account, API key, device ID or user identifier. MusicBrainz requests carry only the app’s User-Agent. | Must |
| PRV-5 | Online requests go only to MetaBrainz (MusicBrainz, Cover Art Archive, ListenBrainz) and Wikimedia (Wikidata, Wikipedia, Commons) hosts, plus the Internet Archive (archive.org) for the cover images the Cover Art Archive redirects to, VideoLAN's MusicBrainz mirror (mb.videolan.org) if the user picks it for MusicBrainz requests (album lookups and artist info), and LRCLIB (lrclib.net) for lyrics (PLY-14, the user's choice, 2026-12-25). | Must |
| PRV-6 | A request log on the phone lists every request: time, host and what was asked. It is never sent anywhere. | Must |
| PRV-7 | An optional proxy setting routes all requests through a local proxy such as Orbot. | Should |
| PRV-8 | A build flavour without the INTERNET permission is published alongside the standard one. | Should |
| PRV-9 | Crash details are kept on the phone, and the user can choose to export them to a file. | Should |
| OSS-1 | Every library, tool and data source is open source or openly licensed, and listed with its licence in settings → about. | Must |
| OSS-2 | The app has no dependency on Google Play services. | Must |
| OSS-3 | Bios show Wikipedia’s CC BY-SA attribution; artist images show their Commons credit. | Must |

## Library and metadata

The library comes only from folders the user picks, tags are read from the files, and edits go to the app’s database first.

| ID | Requirement | Priority |
| --- | --- | --- |
| LIB-1 | The user adds and removes music folders through the system folder picker. Nothing outside those folders is scanned. | Must |
| LIB-14 | The scanner walks every subfolder of each picked folder and assumes no layout (artist/album, flat, label/year/album, mixed). The user is never asked how the library is organised. | Must |
| LIB-2 | Tags are read from FLAC, WAV, AIFF, ALAC/M4A, MP3, AAC, Ogg Vorbis and Opus files, including multi-value fields. | Must |
| LIB-3 | A rescan reads only files whose size or modified time changed. It runs on app open (at most every 5 minutes) and on request. | Must |
| LIB-4 | Tracks are identified by folder plus relative path, with a content hash to rematch moved or renamed files. URIs are never used as keys. | Must |
| LIB-5 | Albums group by MusicBrainz release ID when present, otherwise by album title plus album artist (falling back to artist). | Must |
| LIB-6 | Albums group by tags, not folders. Tracks with the same album key in different folders stay separate editions when their disc and track numbers collide, or when their years differ. | Must |
| LIB-7 | Tracks with the same album key whose disc and track numbers don’t collide merge into one album wherever they sit (disc subfolders, one flat folder), ordered by disc then track. | Must |
| LIB-8 | Compilations (“Various Artists” album artist or the compilation flag) are grouped as compilations and listed under `appears on` for each track artist. | Must |
| LIB-9 | Albums sort by original date (ORIGINALDATE, ORIGINALYEAR or TDOR), then a stored MusicBrainz first-release date, then DATE; ties by title; undated last. | Must |
| LIB-10 | Release type comes from the RELEASETYPE tag; untagged albums count as albums. | Must |
| LIB-11 | Artwork comes from the embedded cover, then a cover, folder or front image in a folder holding the album’s tracks, or in their common parent when the album spans several folders, then an image there named after the album, then the only image there unless it is a back or disc scan. An album with none shows a placeholder: an outline square with its title. | Must |
| LIB-12 | Artist images come from `artist.jpg` or `artist.png` in a folder at or above the album’s folders (up to the picked folder) whose albums all share that album artist, else a mosaic of the artist’s covers (online images: ONL-5). | Must |
| LIB-13 | Artist names sort by the artist sort tag when present, and ignore a leading “The” when not. | Must |
| LIB-15 | Files with no album and no artist, even after their path is read (LIB-16), (saved from messages, voice notes) are hidden by default. A setting shows them, all together as one album, “unknown album”. | Must |
| LIB-16 | A file with no title, artist, album artist or album tag takes them from its path: its name (`Artist - Album - 01 Title`, `01 Title`) and the folders below the picked folder (`Artist - Album`, `Year - Album`, an artist folder above a dated album folder, one with disc folders, or one whose files name that artist, `CD1`; ` _ ` reads as ` - ` after an artist the folders name). A folder names the album only when the folders also name an artist or it’s dated; with no artist anywhere nothing is taken. | Must |
| MET-1 | Every tag field can be edited for a track, or for all tracks of an album at once. | Must |
| MET-2 | Edits are stored in the app’s database with the original value kept, and override the file’s value everywhere in the app. | Must |
| MET-3 | A setting, off by default, also writes edits to the files. Turning it on asks for write access to the music folders. | Must |
| MET-4 | Before writing to a file, the app saves its tag block; after writing, it re-reads the file. A failed check restores the saved tags and reports it. | Must |
| MET-5 | Every edit can be reverted, including written ones. | Must |
| MET-6 | `update album info` matches one album against MusicBrainz by album artist, title, track count and track lengths, shows a field-by-field preview, and applies only after confirmation. | Must |
| MET-7 | A match stores MusicBrainz IDs, the original date, the release type and sort names. | Must |

## Browsing

The two ways in are album and artist → album. The album grid sorts newest first by default, and can sort by title or artist instead; artist pages are chronological.

| ID | Requirement | Priority |
| --- | --- | --- |
| BRW-1 | The library is a pivot with `albums`, `artists` and `playlists` pages, looping, with every label tappable. | Must |
| BRW-2 | `albums` shows every album as a two-column grid whose right column is offset by 0.4 of a tile, each cover with an edge light and bevel. | Must |
| BRW-3 | `albums` sorts by release year, newest first by default; by title (A–Z); or grouped by album artist (A–Z by sort name). The list head shows the current sort (`year`, `A–Z` or `artist`): tapping it steps to the next, and its arrow flips the direction. Artist pages sort chronologically with a one-tap toggle for oldest- or newest-first. Both choices are remembered. | Must |
| BRW-4 | Headers follow the sort: the year (only years that have albums), the title's first letter, or the album artist's name. Tapping a year opens a decade jump list; a letter or an artist opens a letter jump list. | Should |
| BRW-5 | `artists` lists album artists alphabetically, each with an image and “N albums”, with letter headers that open a letter jump list. | Must |
| BRW-6 | An artist page shows the artist's name over an `albums · about` pivot. Albums are grouped by release type. | Must |
| BRW-7 | An album page shows art, title, artist, year, type, track count, length, format line and tracks, with disc headers for multi-disc albums. | Must |
| BRW-8 | Reissues show both years (“1973 · this release 2011”) when both are known. | Should |
| BRW-9 | A tap on an album’s art plays it; a tap on a track plays the album from that track. | Must |
| BRW-10 | Long-press selection of albums offers `play next`, `add to queue` and `add to playlist`. | Must |
| BRW-11 | A `search` button finds albums, artists and tracks in the library, with results as you type. | Should |
| BRW-12 | The user picks the accent color in settings → look, from Metro's accents (as podist). | Must |
| BRW-13 | Album pages, and artist pages, can take their accent from a prominent color in the album's artwork instead, as a setting (the user's idea, 2026-12-21). | Should (stretch) |

## Playback and fidelity

Every supported file plays at its full bit depth and sample rate through the app’s own pipeline, gaplessly, with the format always visible.

| ID | Requirement | Priority |
| --- | --- | --- |
| PLY-1 | The app plays FLAC, WAV (integer and float PCM), AIFF, ALAC, MP3, AAC, Ogg Vorbis and Opus. | Must |
| PLY-2 | FLAC and WAV play correctly at 16, 24 and 32 bits (FLAC at 16 and 24; 32-bit FLAC is unsupported for now) and every standard rate from 44.1 to 384 kHz. Verified with a test file set. | Must |
| PLY-3 | Decoding happens in the app (Rust decoders), not in the phone’s platform codecs. | Must |
| PLY-4 | No stage in the app reduces precision: output goes to Android in float or 32-bit integer at the file’s sample rate when the device accepts it. | Must |
| PLY-5 | Playback is gapless within and across albums, trimming encoder delay and padding from MP3 and AAC. | Must |
| PLY-6 | ReplayGain modes: off, auto (album gain for album blocks, track gain for song shuffles and single tracks), track and album, plus a preamp. Peaks prevent clipping. | Must |
| PLY-7 | The system equalizer is offered when the phone has one. | Should |
| PLY-8 | Playback runs as a media session with notification, lock screen and Bluetooth controls, and survives the app being closed. | Must |
| PLY-9 | Now playing shows the artist ghost title, art with reflection over its blurred backdrop, titles, seek bar, “track N of M”, the format line and controls. | Must |
| PLY-10 | Audio focus is handled: pause for calls, duck or pause for notifications per Android’s rules, pause when headphones are unplugged. | Must |
| PLY-11 | The playing position and queue are restored after the app or phone restarts. A song shuffle is not: it lasts until the app closes, and playback restarts at the next queued album. | Must |
| PLY-12 | Fine scrubbing in now playing: the seek bar can be moved precisely enough to find a passage to the second, for a musician or close listener studying a specific passage (the user’s idea, 2026-12-21). | Should |
| PLY-13 | A waveform of the playing track in now playing, shown or hidden by a toggle, for finding a passage by eye (the user’s idea, 2026-12-21). | Should |
| PLY-14 | Lyrics in now playing, in place of the art, shown or hidden by a toggle: the file's own (embedded in its tags, or a `.lrc` file beside it with the same name), else, with lyrics lookups on, LRCLIB's, looked up when shown. Time-synced lyrics follow the song, the current line highlighted; a tap on a line does nothing (the user's choices, 2026-12-25). | Should |

## Queue and shuffle

The queue is a list of blocks (album, playlist or shuffle mix), and every way of starting playback follows the rules below.

| ID | Requirement | Priority |
| --- | --- | --- |
| QUE-1 | Playing an album (from its art, a track, or a selection) replaces the current block with that album and keeps the rest of the queue. | Must |
| QUE-2 | `play next` inserts an album or playlist (or, from search, a song alone) right after the current block; while a playlist plays, right after its playing entry. | Must |
| QUE-3 | `add to queue` adds an album or playlist (or, from search, a song alone) at the end. | Must |
| QUE-4 | `play` on a playlist replaces the current block with the playlist. | Must |
| QUE-5 | `shuffle songs` replaces the whole queue with one block of every track in the current view (library, artist or playlist), shuffled. | Must |
| QUE-6 | `shuffle albums` replaces the whole queue with one block per album in the current view, in random order, each played in track order. On a playlist, it shuffles the entries. | Must |
| QUE-7 | When a block ends it leaves the queue, and the next block starts with no gap. | Must |
| QUE-8 | The queue screen shows blocks in order, the current one expanded with the playing track in the accent; selected blocks can be moved next or removed. | Must |
| QUE-9 | A `next album` command skips to the start of the next block (in a playlist, its next entry), from the app, notification and car. | Should |

## Playlists, backup and restore

Playlists live in the app’s database, mix whole albums with single tracks, and come back intact from an Android backup or a manual export.

| ID | Requirement | Priority |
| --- | --- | --- |
| PLS-1 | The user creates, renames and deletes playlists. | Must |
| PLS-2 | A playlist entry is either a whole album or a single track, in a user-set order. Album entries follow the album, including later edits and added tracks. | Must |
| PLS-3 | Entries can be added from any album, track or selection, and reordered or removed by selection. | Must |
| PLS-4 | A playlist whose files are missing shows those entries greyed with “file not found”, and keeps them until the user removes them. | Must |
| BAK-1 | Playlists, edits, settings and the queue are included in Android Auto Backup and device-to-device transfer. | Must |
| BAK-2 | Rebuildable data (scan cache, thumbnails) is excluded, keeping the backup well under Auto Backup’s 25 MB per-app limit. Target: under 5 MB for 50,000 tracks and 500 playlists. | Must |
| BAK-3 | The database is checkpointed before a backup so the backed-up copy is consistent. | Must |
| BAK-4 | After a restore, the app asks the user to pick the music folders again, rescans, and rematches every playlist entry and edit by relative path, then by content hash. | Must |
| BAK-5 | After rematching, the app reports how many entries matched and lists any that didn’t. | Must |
| BAK-6 | The user can export the library data (playlists, edits, settings) to a file they choose, and import it on any install. | Must |
| BAK-7 | Backup and restore are tested with `bmgr` on every release: a backup, an uninstall, a reinstall and a restore. | Must |

## Details view and library health

Every album and track has a details view showing its exact format, and the library health screen finds the metadata problems that break an album-first library.

| ID | Requirement | Priority |
| --- | --- | --- |
| DET-1 | A track’s details show container, codec, lossless or lossy, bit depth (where the format has one), sample rate, channels, average bitrate, duration, size and path. | Must |
| DET-2 | Details show every tag, where each value comes from (file or library), MusicBrainz IDs, and ReplayGain gain and peak values. | Must |
| DET-3 | An album’s details summarise its tracks’ formats and list any track that differs. | Must |
| DET-4 | While something plays, a signal path shows file format, decoded format, whether Android resamples or mixes, and the output device with its rate. | Must |
| DET-5 | The signal path shows only what Android reports; anything it can’t determine is shown as unknown. | Must |
| DET-6 | A format line (“FLAC · 24-bit · 96 kHz”) appears on the album page and now playing, and opens the details. | Must |
| HLT-1 | Library health lists albums with no year, albums split by inconsistent album artists, discs split across folders, duplicate editions, missing art and tracks with no track number, each with a count. | Should |
| HLT-2 | Each health issue opens the affected albums with a fix: edit, merge, or `update album info`. | Should |

## Android Auto and system surfaces

Android Auto is fully in scope for 1.0 and drives the same block queue as the phone.

| ID | Requirement | Priority |
| --- | --- | --- |
| AUT-1 | The app is a Media3 media library service that Android Auto lists and plays from. | Must |
| AUT-2 | The browse root has `albums`, `artists`, `playlists` and `queue` tabs. | Must |
| AUT-3 | Albums are shown as a chronological grid and are both playable (whole album) and browsable (tracks). | Must |
| AUT-4 | Playing from the car follows the same queue rules as the phone (QUE-1 to QUE-6). | Must |
| AUT-5 | Album subtitles read “artist · year”; artist subtitles read “N albums”. Long text is cut on grapheme boundaries. | Must |
| AUT-6 | Custom commands offer `shuffle albums`, `shuffle songs` and `next album`. | Must |
| AUT-7 | Voice and text search always return a result list, empty if nothing matches, searching albums, then artists, then tracks. | Must |
| AUT-8 | Items requested by media ID alone are rebuilt from the library with full titles and artwork. | Must |
| AUT-9 | Settings include Android Auto setup help for builds not installed from the Play Store, in podist’s style. | Must |
| SYS-1 | The media notification and lock screen show track, album · artist and full-resolution art, with previous, play/pause, next and `next album`. | Must |
| SYS-2 | The launcher icon is a record seen from above, on black, whatever the accent: a grey rim, a white label ring with a curve beneath it, and a tonearm in half-white. | Must |

## Online features (opt-in)

All online features are off by default and run only on a user action, under the privacy rules PRV-2 to PRV-7.

| ID | Requirement | Priority |
| --- | --- | --- |
| ONL-1 | Settings → online has a master switch and one switch per feature, each saying in one line what it sends and to whom. | Must |
| ONL-2 | MusicBrainz requests are limited to one per second and carry a User-Agent naming the app, its version and its project page. | Must |
| ONL-3 | Every result is cached until the user taps `refresh`. | Must |
| ONL-4 | Cover lookups fetch the Cover Art Archive front image for a matched release, at the user’s request. | Should |
| ONL-5 | Artist info shows the Wikipedia summary (via MusicBrainz and Wikidata) and the Wikidata image, each with its attribution. | Should |
| ONL-6 | ~~Related artists show MusicBrainz relationships (`related`) and ListenBrainz similar artists (`similar`) as separate lists.~~ Dropped (the user's choice, 2026-12-24: only the bio, photo and links were wanted). | — |
| ONL-7 | Official links come from MusicBrainz artist URL relationships (official homepage, Bandcamp, ticketing) and Wikidata’s official website. Not mail-order: those name any shop selling the records, not the artist's own (the user's report, 2026-12-24). | Should |
| ONL-8 | Every link shows its domain, and links on a built-in reseller and marketplace blocklist are never shown. | Must |
| ONL-9 | `tour dates` opens the MusicBrainz ticketing link, shown only when there is one (not the homepage again: the user's report, 2026-12-24). No tour-date feed. | Should |
| ONL-10 | Links open in the user’s default browser, not an in-app web view. | Must |
| ONL-11 | Lyrics lookups ask LRCLIB for the playing song's lyrics by its title, artist, album and length, when lyrics are shown and the file has none (PLY-14). | Should |

## Accessibility and performance

The app follows podist’s accessibility rules and stays fast on libraries of tens of thousands of tracks. Performance numbers are targets to confirm on a mid-range phone in M1 and M2.

| ID | Requirement | Priority |
| --- | --- | --- |
| ACC-1 | Every control has a TalkBack label; ghost titles and reflections are hidden from TalkBack. | Must |
| ACC-2 | Touch targets are at least 48 dp. | Must |
| ACC-3 | All text sizes are in sp and the layouts hold at the largest system font size. | Must |
| ACC-4 | With “remove animations” on, screens switch without motion; the pivot still follows the finger. | Must |
| ACC-5 | Album tiles read as “album title, artist, year” to TalkBack, in reading order across the staggered columns. | Must |
| PRF-1 | Target: first scan of 10,000 tracks under 2 minutes; a rescan with no changes under 10 seconds. | Must |
| PRF-2 | Target: cold start to a usable library under 1 second with a 50,000-track library. | Must |
| PRF-3 | The album grid scrolls at the display’s full frame rate with thumbnails loading in. | Must |
| PRF-4 | Scanning and lookups never block the UI or playback. | Must |
| PRF-5 | Target: no more than 2% battery per hour of screen-off playback of 16-bit FLAC on a test phone. | Should |
| PLT-1 | Minimum Android version: Android 12 (API 31). Targets the latest SDK. | Must |

## Deferred items and open questions

These are planned for after 1.0 or still need a decision; the roadmap places the deferred ones.

### Deferred

| ID | Requirement | Notes |
| --- | --- | --- |
| LTR-1 | Bit-perfect USB output through Android 14’s preferred mixer attributes, as a setting that disables app volume, ReplayGain and the equalizer while on. | Device support varies by maker |
| LTR-2 | DSD (DSF and DFF): pass-through to DACs that accept it, PCM conversion otherwise. | Needs LTR-1 for pass-through |
| LTR-3 | MQA pass-through to MQA DACs only. No decoding: the decoder is closed source. | Needs LTR-1 |
| LTR-4 | More formats: WavPack, APE, Musepack. | Through FFmpeg |
| LTR-5 | AcoustID fingerprint matching as a per-album fallback for `update album info`. | Needs a registered application key |
| LTR-6 | ReplayGain (EBU R128) analysis on the phone for untagged albums. |  |
| LTR-7 | An events list from MusicBrainz events, filtered on the phone by a city the user types. | MusicBrainz event data is sparse |
| LTR-8 | Optional signal-path diagnostics (stretch goal): with root, or adb-level access, the signal path (DET-4) also shows the Bluetooth codec in use, with its rate and bit depth, and the rate Android's mixer really runs at for every output, read from `dumpsys`. An advanced setting, off by default; parsing is best-effort and falls back to what Android reports publicly. | Android has no public API for the codec (`BluetoothA2dp.getCodecStatus` is a system API). Test both access routes first: root (`su`), and adb-granted `DUMP` or Shizuku |

### Settled questions

- **Name.** groovist. Package ID `io.github.groovist.app`, never to change. A wordmark is still needed.
- **Licence.** MIT where possible; GPL-3.0-or-later only for the parts that depend on copyleft code.
- **Minimum Android version.** Android 12 (API 31), for the newer backup rules format (and AAudio 32-bit integer output). Predictive back needs Android 13 and is simply absent on 12.
- **Distribution.** F-Droid only, as podist.
- **Shared code with podist.** The reusable audio crates move out of podist into their own repository, used by both apps as a git dependency: tonearm, https://github.com/podist/tonearm. The theme and components start as a copy of podist’s and diverge.
