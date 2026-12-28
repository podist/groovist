# Album player design notes

Dec 20, 2026 · @Zach

## Overview and principles

The album player is a local, album-first music player for Android in podist’s Zune HD / Metro style: the album is what you browse, queue and play. These notes record its look, screens, data model and playback design, with the reason for each decision. Requirements and the roadmap are separate docs.

It keeps podist’s five principles unchanged:

- **Type is the structure.** No boxes, cards or dividers.
- **Black, white, one accent.** True black, white and one grey for text, one user-picked accent.
- **Lowercase chrome, sentence-case content.** Headers, pivot labels and actions are lowercase; album, artist and track names keep their own case.
- **Motion is navigation.** Nothing moves for decoration.
- **Built from primitives.** Compose `foundation`, no Material 3 components except where accessibility needs them.

Five more are specific to this app:

- **The album is the unit.** Browsing, the queue, shuffle and Android Auto all deal in whole albums. Songs are reachable but never the main path.
- **Files are the truth.** Tags in the user’s files come first. The app’s database stores corrections and app data on top, and writes to files only when the user turns that on.
- **Offline by default.** Nothing leaves the phone unless the user turns on an online feature and then acts. There is no analytics, crash reporting or account.
- **Fidelity is visible.** The app decodes at full resolution and always shows the format and the signal path.
- **Chronology is real.** Albums sort by original release date, so a 2011 remaster of a 1973 album sits in 1973.

The shell is Kotlin over a Rust core, as in podist. The audio crates are shared with podist through their own repository; the theme and components start as a copy of podist’s and are groovist’s own from then on.

## Theme

The theme starts as a copy of podist’s: the same `Palette`, `Accent`, `Type` and `Space` objects, Selawik 1.01, true black, the six Metro accents and the same motion specs. This app adds only the tokens below, all for artwork and artists.

### Accent uses

The accent is allowed for five things: progress, selection, focus, the playing track’s title, and the current block in the queue. Album and track counts stay grey, because here they are totals, not news to act on (in podist the accent counts mean something new).

### New tokens

| Token | Value | Use |
| --- | --- | --- |
| Grid margins | 20 dp left, 12 dp right, 12 dp gutter | The album grid. The narrower right edge keeps the Metro lean to the left. |
| Tile size | Half the remaining width, square | Album tiles |
| Column offset | Right column starts 0.4 × tile height lower | The staggered grid |
| Tile spacing | 24 dp between a caption and the next tile | Both columns |
| Edge light and bevel | Light from the top left: 1 dp top edge white at 35% and left at 18%; 1.5 dp bottom edge black at 55% and right at 35%; a sheen from white 10% at the top, clear by 45%, to black 22% at the bottom | Every cover, wherever it shows. Depth in the grid and lists, where a reflection didn’t come across; keeps near-black covers off the background |
| Tile caption | Title 15 sp Regular white, one line; artist · year 12 sp grey | 4 dp under the art |
| Artist row image | 56 dp square, no rounded corners, on podist’s row reflection | Artist list |
| Artist header | Full width, 4:3, darkened toward the bottom | Artist page |
| Album art | Full width minus margins, beveled, on a 30% reflection (2 dp gap, fading out within 15% of its height) | Album page and now playing: the only reflections on covers |
| List head | One line at 19 sp, 48 dp tall | Sort line at the top of a list |

The bevel and reflection values are starting points. Judge them on a real phone in daylight, as podist’s reflections were.

## Components

The app reuses podist’s components as they are: pivot screen and header, tilt pressable, action, mini player, progress line, line field, list picker, setting row, ghost title and running dots. One change to the list picker (the user's call, 2026-12-23): a list shorter than the screen sits at its foot, in the thumb's reach, with its title above it (19 sp in grey, so it doesn't read as a choice); a long one fills the screen and scrolls as before. The new ones below are the same kind of thing: text, artwork and spacing on black.

Every tappable thing shows the press, as Windows Phone's tilt effect did: it goes in (to 97%; text and other small targets to 92%), dims to 60% and tilts toward the finger, within 50 ms. A quick tap holds that for 90 ms before it acts, so it's seen before the screen changes (the user's ask, 2026-12-22: tapped text gave no sign). Off with system animations.

| Component | What it is | Notes |
| --- | --- | --- |
| Album tile | Square beveled artwork, then a two-line caption | Tap opens the album. A long press selects it. |
| Staggered grid | Two columns of album tiles, the right column offset by 0.4 of a tile | Scrolls as one list. Section headers (a year, a letter or an artist) span both columns. |
| Artist row | 56 dp image on its reflection, the name at 24 sp, “N albums” at 12 sp grey | Name sorts by the artist sort tag (“Beatles, The”) but shows as tagged |
| Album row | 56 dp art, title at 24 sp, then “year · N tracks · length” in grey | Artist pages, playlists and the queue |
| Track row | Number, title at 19 sp, length right-aligned in grey | The track artist shows in grey under the title only when it differs from the album artist |
| Disc header | “disc 2” at 12 sp grey, lowercase | Only on multi-disc albums |
| List head | One 19 sp line at the top of a list: the sort on the right (in `albums`, only the current sort and its arrow, ↓ for descending or ↑ for ascending; on artist pages, the order toggle). The library's shuffles are in `⋮` at the bottom right; an artist's in `⋮` at the top right of its page | The one exception to podist’s single 32 sp action style, like podist’s `select all` line |
| Jump list | A full-screen grid of letters or decades, from a tap on a section header | Metro’s jump list. Empty letters or decades show in the disabled grey. Letters: `#`, A to Z, then any other letter the list has, four across. Decades: every decade from the oldest to the newest, then `no year` if there are undated albums, two across. A cell goes to the first header that files under it; an artist header files under its sort name’s letter, and `Various Artists` and `unknown artist` open no jump list. |
| Format line | One grey line: “FLAC · 24-bit · 96 kHz” | Album page and now playing. A tap opens the details view. |
| Signal path line | “decoded at 24-bit / 96 kHz · resampled to 48 kHz · USB DAC” | Details view and now playing, while something plays |
| Queue block row | Album row with a block label: “album”, “playlist”, “shuffle” or “song”; a playlist shows a 2×2 mosaic of the covers of its first entries | The current block is expanded and its title is in the accent |
| Link row | The link’s name at 19 sp with its domain under it in grey | Every outbound link shows its domain before the tap |
| Health row | An issue (“12 albums with no year”) and a `review` action | Library health screen |

Selection works as in podist: a long press selects, taps add or remove, actions appear at the bottom, and selected titles turn the accent with no check boxes.

## Screens and flows

The library is home and everything else is one level deep, with predictive back. A tap on an album opens it; a tap on its art or a track plays it.

### Library pivot: `albums · artists · playlists`

- **albums.** The staggered grid of every album, in one of three sorts picked from the list head, remembered:
  - **year** (default ↓): newest first by sort date (LIB-9), headed by each year that has albums; ↑ is oldest first. Undated albums come last either way, under `no year`. A year header opens a decade jump list.
  - **A–Z** (default ↑, A to Z; ↓ is Z to A): by title, case and accents ignored, headed by the title's first letter, with `#` (first in A to Z, last in Z to A) for every title starting with a digit or symbol. A letter header opens a letter jump list.
  - **artist** (default ↑, A to Z): grouped by album artist sort name (LIB-13), each group headed by the artist's name as tagged, compilations under `Various Artists`, and albums with no artist tag at all last under `unknown artist`; within a group, albums oldest first (a discography). The arrow flips the artists' order only. An artist header opens a letter jump list.
  The list head shows only the current sort, on the right. Tapping its name steps to the next (year → A–Z → artist → year), in that sort's default direction; tapping the arrow flips the direction. Both shuffles are in `⋮` at the bottom right, beside `search`, on every library page; its menu rises above it. Section headers are 34 sp Light.
- **artists.** Album artists in alphabetical order by sort name, with letter headers that open a letter jump list. Artists who only appear on tracks are left out here; they are reachable from a track’s artist line.
- **playlists.** Each playlist as a row: a 2×2 mosaic of its first four covers, its name, and “N items · length”. `new playlist` sits 40 dp below the list.

The page last open is kept while an album, artist or now playing is over it.

A `search` icon, pinned at the foot of the library beside `⋮`, opens a search line field; results come as you type, grouped as albums, artists, then tracks. Each word typed must start a word of the result (case and accents ignored), so “the” finds “Where the Heart Is” but not “Weather”; albums match on title and artist, tracks on title and artist, artists on name. Results starting with the whole query come first, then alphabetical, up to 50 a group. The search runs once typing pauses for 150 ms. A track opens a menu, full screen like the other pickers and titled with the song: `go to album`, `play`, `play next`, `add to queue` and `add to playlist`. `play`, `play next` and `add to queue` act on the song alone, as a one-song block. Back from a result returns to the search as it was. The core folds every album, artist and track once into an in-memory index on the first search after a regroup, and drops it at the next regroup, so a keystroke scans memory, not the database. Settings is a thin outlined cog at the bottom left of the library pages, in a 48 dp target, rather than podist's `settings` action: a full-width action at the foot of every page looked plastered on.

### Artist

The artist’s name as a ghost title over an `albums · about` pivot. The page shows no artist image: the album covers carry it.

- **Artist image** (in the `artists` list). In order: an `artist.jpg` (or `artist.png`) in a folder at or above the artist’s album folders, up to the picked folder, whose albums all share that album artist; then, only with artist info and artist photos on, the Wikidata image from Wikimedia Commons, once the artist's `about` has found it (no request is made for the list; the credit is on the `about` page; turning either off forgets them); otherwise a 2×2 mosaic of the artist’s four newest covers, or its one cover when it has fewer than four, or the no-cover placeholder with the artist’s name.
- **albums.** Releases grouped by type with lowercase section headers (`albums`, `eps`, `singles`, `live`, `compilations`, `appears on`), each in the chosen order. The list head carries the order toggle (`oldest first ↑`, the default, or `newest first ↓`, remembered across artists); both shuffles, which apply to this artist only, are in `⋮` at the top right. Each album is a row: its 140 dp cover, the title at 24 sp (up to two lines), and “year · N tracks · length”. The order toggle sits on the right, as in `albums`.
- **about.** Offline, it shows what the library knows: album count, years active in the library, total length, counting the artist's own albums and not the compilations it appears on. With online artist info on, it adds the photo, the bio and official links (see Artist info).

### Album

The art as large as fits, on its reflection; the title at 28 sp Light; the artist (opens the artist); then “year · type · N tracks · length” and the format line.

- A tap on the art plays the album from the start. A tap on a track plays the album from that track.
- The track list follows, with disc headers on multi-disc albums. The playing track’s title is in the accent.
- Actions 40 dp below the list: `play next`, `add to queue`, `add to playlist`, `details`, `update album info`.
- A remastered or reissued album shows both years: “1973 · this release 2011”.

### Now playing

The mini player is the same sheet collapsed: one strip along the bottom of every screen, standing on the playing album's blurred art. Opening it (a tap or a swipe up) raises the sheet from there: the mini player fades, the cover grows from its thumbnail into its place, and now playing fades in; closing (`⌄`, back, or a drag or fling down) runs it backwards, following the finger while dragged. A thin header bar at the top holds `⌄` at the left and `⋮` at the right, where a cast button would go later. Under it, the artist as a ghost title; the art on its reflection over the same art blurred and darkened; the track title (opens details) and the album (opens it); the seek bar and times; “track 3 of 11” and the format line, with the signal path under them while it plays (both open the track's details); then back · play/pause · forward in thin rings. `⋮` opens a short menu with `next album` (QUE-9), `show waveform` (PLY-13) and `show lyrics` (PLY-14). A long press on the art (or the lyrics in its place) shows the same actions as large text buttons, centred where the art was, in reach without stretching to the corner (the user's ask, 2026-12-26); an action, a tap beside them or back puts the art back. A double tap on the art plays or pauses. The notification and lock screen carry `next album` as a custom button beside next.

For a musician or close listener working on a passage (PLY-12, PLY-13): the seek bar allows fine scrubbing, and a toggle shows the track’s waveform. Fine scrubbing works by distance: a sideways drag on the seek bar starts at the finger, and sliding the finger up or down, away from the bar, slows the scrub in steps of 40 dp (either way: the user's choice, 2026-12-28, who wanted to try up) (full, half, a fifth, then fine at a twentieth: about a second per 70 px on a 4-minute track; the user's choices, 2026-12-28, after 56 dp steps reached too far down and a tenth didn't zoom far enough). The position moves with the finger at the current speed, so changing speed never jumps. While scrubbing, the speed replaces the album line just above the bar (`full speed · slide up or down to scrub more finely` at first), or the track line below it (at its size, in white) once the finger is above the bar, out from under it; the times under the bar follow to the second. A drag that starts on the bar is the bar's: sliding down doesn't close the sheet. Fine scrubbing done 2026-12-22. The waveform (done 2026-12-22) replaces the seek line with 120 bars 40 dp tall, the played part in the accent, and scrubs the same way; `show waveform` / `hide waveform` in `⋮` toggles it, kept as a setting. The bars are loudness (RMS) scaled to the track's loudest stretch, not peaks: a loud master's peaks sit at full scale nearly everywhere and draw a flat wall. The Rust core decodes the track once a session for it (the loudness of every 10 ms of the last eight kept in memory), the line showing until it's ready; a newer track's waveform abandons an older one still decoding. With the waveform shown, slower scrubbing zooms in to the share of the track it covers (the user's idea, 2026-12-23; their choices, 2026-12-27): half the track at half speed, a fifth at a fifth, a twentieth at fine, with the play position under the finger (the user's choice, 2026-12-28, replacing the middle of 2026-12-27): while the drag goes on at one speed the view stands still and the play position moves with the finger, and the view stops at the track's ends. With the waveform zoomed, a finger within 48 dp of either end of the bar scrolls on toward it, up to a view's width a second at the very end, so the song's start (or end) is in reach from wherever the finger slowed down (it is often near the bar's edge there). Each zoom draws about 120 bars, finer ones made from the same decode (240, 600 and 2,400 across the track, each scaled to its own loudest bar), and eases in and out over 150 ms. Past the track's ends the view is empty. At full speed the waveform shows the whole track, as before. While scrubbing during playback, the sound under the finger plays, as a DAW's scrub does (the user's choice, 2026-12-27): following the finger, eased over 200 ms, at the track's own pitch: slower drags stretch it, faster ones skip through it in pieces, a backwards drag steps back in forward slices, and a still finger is silent. The first version followed the finger within 30 ms with the pitch moving like tape; the user heard only a high whir and couldn't make out the song (2026-12-28), so it keeps the pitch now (slices lined up with each other, in tonearm: 60 ms at first, 100 ms since the user found 60 a little glitchy, 2026-12-28). Playback holds meanwhile and goes on from where the finger lets go; hearing the scrub over the music would be two copies of one passage (provisional: the user left this open). Paused, a scrub is silent (the user's choice, 2026-12-27): it uses playback's audio focus and takes none of its own, after focus for a paused scrub kept colliding with pauses for other apps' audio, stops and an album's end through six reviews. The sound comes from the track opened a second time, with its gain as it plays, and played by tonearm's scrub voice on the render side, past the 2 to 4 s ring (tonearm's design notes, Scrubbing). Rust owns the scrub and publishes it in the player state: any request other than the finger's own (play, pause, a seek, a skip, the queue) ends it, after the request, as do headphones coming out and lost focus (both pause) and the screen closing mid-drag. Rust notes the track at a drag's start, sounding or not; the let-go seeks to where the finger is, unless another track has taken its place meanwhile, and after an album's end it plays again, as any seek does. Any finger-up seeks, as the bar always has (a touch the system cancels too); a drag cut off, as by the screen closing, lets go without a seek. tonearm's decode thread lets go of the held audio, in order after the seek or load asked for first, so nothing from before the scrub is heard. All the drag's calls take one path, through the media session, so they arrive in order.

### Lyrics

`show lyrics` in now playing's `⋮` (PLY-14; the user's choices, 2026-12-25) puts the playing song's lyrics where the art is, over the same blurred backdrop, until `show cover`; kept as a setting, as the waveform is. The ghost title, titles, seek bar and controls stay.

- **Where they come from,** first found: the file's own time-synced lyrics (an embedded lyrics tag in LRC form, then a `.lrc` file beside it), then its own plain lyrics (the tag, then the `.lrc`), then, with lyrics lookups on, LRCLIB's (time-synced if it has them). Provisional: a synced source beats a plain one, because taggers often embed plain text while `.lrc` files carry the timing. A `.lrc` file belongs to the song with its name in the same folder (`01 Song.flac` and `01 Song.lrc`, case ignored); the scan reads it with the audio and stores its text, so showing it needs no file access.
- **Asked when shown:** LRCLIB is asked only while lyrics are on screen, for the song playing, and for each song that plays while they stay there; never ahead, never in bulk. The answer is kept in `library.db`, a "no lyrics" answer too, so a song is asked about once until `search again` (ONL-3). Nothing is written to the files.
- **Time-synced** lyrics show every line, the current one in white and the rest grey, and scroll to keep the current line a third of the way down; scrolling by hand stops the following until the next line. Lines don't respond to taps (the user's choice). Plain lyrics are one scrolling text.
- **Otherwise** the space says why: `looking up lyrics…`, `no lyrics for this song` (with lyrics lookups off, `no lyrics in this file`), or `couldn't reach LRCLIB`. LRCLIB's lyrics end with `lyrics from LRCLIB` and `search again`; an instrumental shows `instrumental`.

### Queue

The second page of the now playing sheet, a pivot with small headers `now playing · queue` (swipe, or tap a header); the sheet always opens on now playing. Swiping wraps around, as every pivot does, but a header never shows a label twice: a repeat a whole loop away is hidden, fading in as a swipe brings it on (the user's ask). A drag down past the top of the list closes the sheet, as on the player page. The blocks in play order. The current block is expanded to show its tracks, with the playing one in the accent and those played in grey; the others are collapsed album rows (a song shuffle shows as `shuffle songs` with its artist, or `all songs`). A tap on a track, or on a later block, plays from it. A long press selects blocks, with `play next`, `remove` and `cancel` at the bottom. A long shuffle shows the stretch of its tracks around the playing one.

### Playlists

A playlist holds entries of two kinds: whole albums and single tracks, in the order the user set. An album entry follows the album, so later tag fixes or added tracks show up in the playlist.

- Opening a playlist shows its name as a ghost title, `play` (a ringed play glyph and the label, in the accent: the page's one main action), then its entries: an album as an album row (“year · N tracks · length”), a track with “artist · album · length”, a missing one greyed with “file not found”. `⋮` at the top right holds both shuffles, `play next`, `add to queue`, `rename` and `delete` (which asks first). A tap on an entry plays the playlist from it. Editing uses the long-press selection, with `move up`, `move down`, `remove` and `cancel`; the selection stays through moves.
- `add to playlist` (PLS-3) is on the album page's actions, in the album selection bar (albums and artist pages), and a long press on a track of the album page; it opens a list picker of `new playlist`, then every playlist. `new playlist` asks for a name (`save`, `cancel`) on its own screen.
- `shuffle albums` on a playlist shuffles its entries: album entries play whole and in order, track entries play alone. It stays one playlist block, its entries in shuffled order, and comes back after a restart in that order (its seed is saved; entries are ordered by a hash of the seed and each entry, so adding or removing one leaves the others' order alone). In a playlist block, `next album` steps to the start of its next entry (an album or a single track), and from its last entry to the next block (the user's call, 2026-12-23, over leaving the playlist at once).
- A playlist plays as one block (QUE-4), album entries with album gain and single tracks with track gain (PLY-6). A queued playlist follows edits to it at once; one deleted while queued plays on as it was. After a restart it's rebuilt from the playlist's entries.

### Details

Full-screen name-over-value rows in four groups: **file** (container, codec, lossless or lossy, bit depth, sample rate, channels, average bitrate, size, path), **tags** (every field, with where each value comes from: file or library), **musicbrainz** (IDs, when known), and **replaygain** (album and track gain and peak). While something plays, a **signal path** group sits on top.

An album’s details summarise its tracks (“FLAC 24-bit / 96 kHz, all 11 tracks”) and list the exceptions, then every track, each opening its own details. The album page’s format line opens them. Tag rows are editable with a line field (see Library and metadata).

### Update album info

A flow for one album at a time. With album lookups off, it explains what the lookup sends and offers to turn it on.

1. The app searches MusicBrainz by album artist and title.
2. Candidates show title, date, country, label, format, track count, and how many track lengths match (“11 of 11 within 2 s”).
3. The user picks one and sees a preview of every field that would change, old over new.
4. `apply` stores the changes in the library, and also writes them to the files if that setting is on.

### Library health

A list of issue groups with counts: albums with no year, albums split by inconsistent album artists, discs split across folders, duplicate editions, missing art, tracks with no track number. Each opens the affected albums with a fix: edit, merge, or `update album info`.

Settings → library health (`core/src/health.rs`, `Health.kt`), a screen over the library like an album: each issue's line with its count, tapped to list its albums, each opening its page, where its details edit it. Decided with the user (2026-12-23):

- **Split by album artist**: albums of one title whose tracks share a folder, under different album artists (folders are only a hint for the report; grouping still ignores them, so two unrelated `Greatest Hits` in different folders aren't flagged). `merge` sets ALBUMARTIST on every track to the main artist most of them have, featured guests dropped (features show by track).
- **Discs split across folders** and **duplicate editions**: albums of one title and album artist kept apart (colliding disc and track numbers, or different years). Mostly the same track titles (endings such as " - Remastered 2009" or "(Live)" ignored): duplicate editions, with nothing to merge. Different titles, in different folders: split discs; `merge` numbers each part's discs on from the ones before it (a part with two discs keeps them as two), parts in folder-name order with numbers compared as numbers (`CD2` before `CD10`).
- **Only merges that work**: a set is listed as split, and offered a merge, only if grouping, run on its tracks and every track sharing one of their album titles with the merge's edits made, gives one album of just their tracks (so editions with different years, singles, compilations and merges that would take in another album aren't). Each set's merge is worked out with the health and shown with it; tapping applies exactly that, or nothing if the library changed since (the list reloads). Its edits are made together, all or none, through the scanner like any edit (after any running scan; every list reloads after), and every merged album's playlist entries and queued blocks follow it. An artist merge also takes away ALBUMARTISTSORT where tracks have one, so the album sorts by its new artist.
- **No year**, **no art**, and **tracks with no track number** (albums of more than one track): listed to open and edit.
- A merge is tag edits like any other: kept in the library, written to the files if that's on, and revertible. `update album info` joins the fixes when it's built.
- The unknown album is left out.

### Settings

Sections with lowercase names: **library** (folders, rescan, health, write changes to files, export and import), **playback** (ReplayGain mode and preamp, the system equalizer when one exists), **online** (off by default; see Online features), **look** (accent; accent from artwork), **android auto** (setup help), **about** (licences: the data groovist uses, its typeface and every library, each with its licence text; the request log is under online, beside the switches it records), **crash reports** (export to a file, clear; at the top level of settings, not under about).

Each row is its name with a grey line under it. A setting with a state shows it after the name, in the accent color (`replaygain: auto`, `preamp: 0 dB`, `album lookups: on`); the grey line then says what the setting does, the same whatever the state (the user's call, 2026-12-26). A row that opens another screen (a picker, a page, a dialog, or the system equalizer) ends in a thin grey `›` chevron (the user's ask, the same day); a row that acts at once, or only opens Android's file picker, has none. The app's text follows `docs/Anti-voice.md`, whose encyclopedic tone the user asked for the same day.

### First run and restore

First run asks for one or more music folders and nothing else. After a restore from backup, the same screen opens with “The library was restored from a backup. Choose the music folders again to reconnect it to the files.”, then the app rescans and rematches.

- **The screen** (`music folders`): a line saying why, the saved folders (one groovist can’t open says so; a tap picks it again), `choose a folder`, and `done` once one folder can be read. It opens over everything at launch and only then; back leaves the app.
- **Telling a restore from first run** (provisional, not yet confirmed with the user): folders are saved but the app holds a grant for none of them. Folder grants aren’t backed up, so a restore always looks like this; first run has no folders at all.
- **Rematch** (BAK-4): once the user taps `done` and the scan has finished (so a second folder still to pick isn’t reported missing), every saved track reference not at a library path is looked up by content hash and rewritten to the path it was found at (merged into the reference already there, if any). A note in the settings says it is still due, so a restart in between doesn’t lose it.
- **Export and import** (BAK-6), in settings → library: `export library data` saves a copy of `userdata.db` (`groovist-library-<date>.db`) where the user picks. `import library data` asks for a second tap, then replaces the playlists, edits and settings with the file’s (provisional, not yet confirmed with the user: replace, not merge; the folders and the queue stay as they are, except that a queued playlist plays on unsaved, as a deleted one does). Imported playlists get new ids. The look, ReplayGain, the albums sort and the waveform follow at once; the artist page order when an artist next opens. Then a rescan, the rematch and the match report, as after a restore. A file that isn’t an export, or one from a newer groovist, is refused with a message and changes nothing.
- **The match report** (BAK-5), once, over everything: “library reconnected”, “N of M playlist entries found”, “N of M tag edits found” when there are any, and each entry not found as “playlist · title · artist”. `close` or back closes it.

## Library and metadata

The library is built from the folders the user picked, read tag by tag in the Rust core, with the app’s own database layered on top. Nothing comes from Android’s media index.

### Scanning

- **Source.** Only folders picked through the system folder picker, held as persisted read (and, once file writing has been turned on, write) permissions. The scanner walks them, reads tags with lofty, and probes each file’s format.
- **Rescans.** A rescan compares size and modified time and reads only what changed. It runs on app open (at most every 5 minutes, as in podist) and from settings.
- **Cache.** Parsed tags and artwork thumbnails live in the no-backup directory (not the cache directory, which Android may clear while the library still points at them). They can always be rebuilt by a rescan.
- **Stable ids.** Grouping rebuilds albums and artists after every scan, but each keeps its id: an album keeps the old id most of its tracks had (so a track edited into another album, even its first, doesn't take the id with it), an artist the id of its name (case ignored). New ones get ids above every old one. Open pages, and later playlists and the queue, keep naming the same album or artist.
- **Who does what.** Kotlin lists each picked folder through the storage access framework (one query per directory) and hands the whole listing to the Rust core, which forgets what is gone and returns the new and changed audio files. Kotlin opens each of those and passes its file descriptor; Rust reads it with lofty and stores the result. Directories are listed, and files opened, 8 at a time: on the emulator (API 31, the test library), opening a file through the provider cost about 7 ms one at a time and about 1.5 ms with 8 threads, close to direct file access; a call between Kotlin and Rust costs 10 to 20 µs, so the number of calls doesn't matter.
- **Field names.** Tags are stored under Vorbis comment names (`ALBUMARTIST`, `MUSICBRAINZ_ALBUMID`, …) whatever the format, so grouping reads one set of names. lofty's format-independent tag keeps only the fields it knows; fields it doesn't (such as `ITUNES_CDDB_1`) are not stored yet, which the details view's “every field” will need.
- **Folders don't nest.** A folder picked inside one already picked is not added, and settings says why (“not added: Music/Rock is inside Music, so groovist already reads it”). A folder picked around ones already picked replaces them, and settings says so. Either way each file is read once.
- **Lyrics files.** A `.lrc` file is read whole (up to 1 MB, as UTF-8) when it is new or changed, and its text stored, for the lyrics of the song with its name (PLY-14).
- **Unreadable files.** A file with an audio extension that lofty can't read is remembered with its size and modified time and skipped until either changes.

### Identity

A track’s key is its folder plus its path relative to that folder, never its `content://` URI, because folder permissions are not restored with a backup. A second key, a hash of core tags, duration and the first audio frames, rematches files that were moved or renamed. The hash covers ARTIST, ALBUM, TITLE and TRACKNUMBER, the duration, and the first 64 KiB of audio, found past each format's tag and header blocks (for Ogg, the page payloads only). Editing any other tag, or adding art, leaves it unchanged; editing one of those four changes it, but then the path still matches. It is a truncated SHA-256 (16 bytes), and a file stored before hashes existed is read again on the next scan. Every library record (an edit, a playlist entry, the queue) points at these keys.

### Storage

Two SQLite files on one connection, both in the Rust core:

- **`userdata.db`** holds only what the user made: folders, track references, edits, playlists, the queue and settings. It is the one file backed up (BAK-1). It uses SQLite's rollback journal rather than WAL, so every committed write is in the file itself and a backup is consistent whenever it runs, including during background playback, with no log to checkpoint (BAK-3).
- **`library.db`** holds what a scan rebuilds: tracks, their tags, albums and artists. It lives in the no-backup directory (BAK-2), uses WAL, and is recreated empty if it is missing, damaged or from a newer version.

Everything in `userdata.db` points at tracks through one `track_ref` table (the folder's key, the relative path and the content hash). A folder's key is its document provider's authority plus the tree's document ID (`com.android.externalstorage.documents/primary:Music`): both survive a restore, and the authority keeps two providers' IDs apart, so rematching after a restore (BAK-4) updates one row per track. An album in a playlist or the queue is stored by its own identity (release ID, else title and album artist, as LIB-5 groups albums) plus one of its tracks as an anchor. The identity lets the entry follow the album when tracks are added, removed or edited into another album (PLS-2); the anchor finds it again after an album-wide edit changes its identity, and the app updates entries along with such edits.

### Grouping

- **Albums.** A MusicBrainz release ID in the tags decides the album when present. Otherwise the album key is album title plus album artist (falling back to artist). Tracks with the same key stay separate editions when their years differ, or when they sit in different folders and their disc and track numbers collide; library health lists them as duplicate editions.
- **Folders don’t decide.** The scanner walks every subfolder and assumes no layout: artist/album, flat, label/year/album or a mix all work, and the user is never asked how the library is organised. Folders matter only to tell apart albums whose tags look the same.
- **Multi-disc and split albums.** Tracks with the same album key merge into one album wherever they sit (disc subfolders such as “CD1” and “Disc 2”, or one flat folder), as long as their disc and track numbers don’t collide. They are ordered by disc then track number.
- **Compilations.** An album artist of “Various Artists” or the compilation flag makes a compilation. It lists under `compilations` and on each track artist’s page under `appears on`.
- **Artists.** The album artist is the unit of the artist list. Multi-value artist tags are kept as separate artists. Featured artists belong to the track: “Band feat. Guest” (also “ft.”, “featuring”, in brackets or not) files the album or single under Band, and the track keeps its artist as written.
- **Details settled in M1.** A track with no year (DATE) never splits an album: it joins whichever edition it fits. An album's first track by disc and number spells its title and album artists. Artist names that differ only in case are one artist, spelled as first seen; a sort tag (ALBUMARTISTSORT, or ARTISTSORT when the artist stands in for a missing album artist) wins over a sort name made from the name. A compilation flag keys the album on Various Artists, so its tracks stay together whatever their artists. DATE falls back to YEAR. An untagged disc number counts as disc 1, and unnumbered tracks come after numbered ones, in file-name order with numbers read as numbers (`2 …` before `10 …`; a rip with no track numbers plays in order without its names being read as tags). A track with no album tag is a single of its own, titled by its title, wherever it sits (the user's choice: loose files beside an artist's albums are usually singles; the online lookup can identify them later).
- **Tags from the path.** A file with none of the naming tags (title, artist, album artist, album; Bandcamp's WAV downloads, many rips) takes them from its path when it's stored, kept in `library.tag` marked `inferred` so they never pass for the file's own (LIB-16, `from_path.rs`). The name gives `Artist - Album - 01 Title`, `Artist - 01 Title`, `01 Artist - Title` or `01 Title`, with ` _ ` read as ` - ` only right after an artist the folders name (it stands for a `/` or `:` the file system refused: `01-The Danger O's _ Birthday Shoes` under `The Danger O's/`; elsewhere, as in `Song A _ Song B`, it's part of the title); folders below the picked folder give a disc (`CD1`, `Disc 2`, passed over), the album folder (cleaned of `[FLAC]`-style notes; a `(2015)` or leading `(2011)` is the year) as `Year - Artist - Album`, `Artist - Album`, `Artist--Album` or `Album`, and the folder above as the artist (a trailing “Discography” dropped), but only under a folder that is plainly an album's: dated, or holding disc folders, or when the file, numbered as an album's track is, names that same artist (`The Danger O's/Play Their Hits/01-The Danger O's _ …`; an unnumbered `Band/Singles/Band - Song` stays a single) (so `WhatsApp/WhatsApp Voice Notes` and `Recordings/2025` name nothing). When the folders name one artist and the file another (`VA - Summer Hits/01 Band - Song`), the folder's is the album artist, so a compilation stays one album. A file's own fields are never replaced: one with only a track number keeps it. A folder is the album only when the folders also name an artist or it's dated, so a loose file in `Messages` or `Downloads` doesn't become an album of that name; with no artist from anywhere nothing is taken, and the file stays one with no tags. Path tags are made when a file is stored, so a change to these rules comes with a library migration that has files with path tags read again (v7 did for ` _ `). Each file is read on its own, so a file in an album's folder whose name breaks its siblings' pattern (no number, a "feat." artist) can fall out of the album: a known limit. A leading number is always read as a track number (`99 Problems` reads as track 99), a known limit for files with no tags only.
- **Files with no tags.** A track with no album, no release ID, no album artist and no artist, even from its path, (files saved from messages, voice notes) goes in one album, the unknown album: no title, no artist, no release type, never split into editions whatever its tracks' years. It is hidden unless settings › library › files with no tags shows it (LIB-15); hidden, its tracks are in no album, so no list, page or search has them. A track with an artist but no album is still a single of its own.

### Chronological order

The sort key is, in order: ORIGINALDATE (or ORIGINALYEAR, or ID3’s TDOR), then the release group’s first-release date from a MusicBrainz match stored in the library, then DATE (or TDRC, or YEAR). Ties sort by title. Albums with no date sort last under an `undated` header and appear in library health.

### Release types

The RELEASETYPE tag (MusicBrainz style: album, ep, single, live, compilation) decides an album’s section on the artist page. Untagged albums count as albums. A tag holding several types (Picard writes “album; live” in ID3, or one value per type in Vorbis comments) takes the first, except that a `live` or `compilation` after `album` wins, so a live album lists under `live`. Types without a section of their own (broadcast, other, soundtrack…) list under `albums`; the album page still shows the tagged type. A `update album info` match fills the type in.

### Artwork

In order: embedded front cover; `cover`, `folder` or `front` image in a folder holding the album’s tracks, or in their common parent when the album spans several folders; then, only with cover lookups on, the Cover Art Archive front image for a matched release. Thumbnails are cached at tile size.

- **Which cover.** The embedded front cover (else the first embedded picture) of the album's first track that has one, in disc and track order. Otherwise, in the one directory holding the album's tracks (or their common parent): `cover`, `folder` or `front` (in that order, `.jpg`, `.jpeg` or `.png`, case ignored); then an image named after the album (letters and digits compared, the whole name or what follows "Artist - ", so `Kintsugi.JPG` or `Artist - Album.png`); then the only image there. Neither fallback takes an `artist` image or one with a word starting back, inside, inlay, tray, cd, disc, booklet, label or matrix (`CD1.jpg`, `BackCover.jpg`). Only the named images are read during the scan. The scan notes every other image, and after grouping reads just the ones a coverless album would use, then groups again.
- **No cover.** The tile is a square drawn as a 1 dp light grey outline on black, with the album title inside it, top left, at one fixed size, wrapped and then cut off with an ellipsis. The size and grey are settled in the grid's design round.
- **Artist images.** An `artist.jpg` or `artist.png` goes to an artist when every album in and below its directory has that first album artist; the deepest such image wins. One at the top of a folder of several artists belongs to nobody.
- **Thumbnails.** The Rust core decodes images (the `image` crate, JPEG and PNG) and writes each as a JPEG at most 512 px on its longer side, named by a hash of the original image, so an album's tracks with the same embedded cover make one thumbnail. They're made during the scan, on the scan's threads, and live in `art/` beside `library.db`; a regroup deletes those nothing uses. 512 px holds until the grid's design round fixes the tile size. Full-size art for the lock screen comes with playback (M2).

### Edits

Every edit is stored first in the app’s database as an overlay on the file’s tags, with the original value kept.

- With **write changes to files** off (the default), edits live only in the library and the files are untouched.
- With it on, the app also writes the change to the file through lofty, using the write permission on the folder. Before writing it copies the whole file aside (`write.spare` in the no-backup directory, one file at a time); after writing it re-reads the file as a scan does. If writing fails, the written fields don't read back as asked, or any other field reads differently, the copy is put back and the editor says so in one line; the copy is deleted either way. Beside the copy, once it's whole and synced, a record names the file; if the app dies mid-write, or a failed write couldn't be put back, the next start (or the next write) puts the copy back over that file. The copy goes only once it's back, or once the file is gone from a folder that can be reached; while it waits (a card not mounted), no other file is written, since that would replace it. Each format's own tag is changed in place, not rebuilt from lofty's generic one, so fields lofty doesn't model survive: Vorbis comments (FLAC, Ogg Vorbis, Opus) by name, every spelling of the field replaced; ID3v2 (MP3, WAV, AIFF) and MP4 by lofty's split and merge; an ID3v2.3 tag stays v2.3, since some players and car stereos can't read v2.4. An MP3, WAV or AIFF with no ID3v2 tag has the change made in the tag a scan reads (ID3v1, APE, RIFF INFO, AIFF text); a file with no tags at all gets an ID3v2 tag. A field the tag has no key for, or can't hold as asked (an ID3v2.3 tag has no artist sort name and keeps only an original date's year), isn't written, and says so; in a set written together (`update album info`, `update all album info`), the file is written with the rest, and those fields stay edits in groovist only. The file, read again, is stored in the library as a scan would store it. The descriptor is closed through Android, not by Rust, so the provider knows the write is done (the media store then sees the change).
- **When** (the user's call): files are written only when the user saves or reverts, and groovist doesn't play meanwhile. The player pauses and closes every file it has open, keeps any command that comes in, then plays on where it was if it was playing; a waveform waits. If saving takes a moment, the editor says it's writing to the files and playback waits. What other apps do to the files isn't groovist's concern: the user drives the writes, and isn't changing the files elsewhere meanwhile.
- **Not written** (provisional), said in the editor, the edit kept in the library: a file whose values come from its path (LIB-16), since a field written alone would give it tags that say what it is and the path's other values would go (`update album info` tags such files: it writes each file once, with every field of the match).
- **Turning it on** (provisional) walks every folder groovist can't write to through the system folder picker, opened on that folder, one at a time; it turns on once every folder is writable. A folder not picked again leaves it off, and the row says which. With it on, a newly added folder keeps write access too. Turning it off keeps the folders' write access, so written edits can still be reverted.
- **Reverting a written edit** (MET-5) writes the old values back into the file, whatever the setting, then drops the edit. Once groovist has written to a file, the edit keeps what the file had before until it's reverted or its window ends, whatever later edits or failed writes do. The details say "in the file too" only while the file holds the edit's current values. That's possible for 30 days after the last write (provisional length); after that the edit is dropped and the file's values are the truth again, unless it was edited since without being written, which stays as a library edit. A revert is written even to a file whose values now come from its path (the edit took its last naming field away). A write counts only once the provider has the file closed; if the player doesn't let go of its files, nothing is written and the editor says so. Saving the value a written file already holds keeps the edit, since it holds the way back. - **Covers are edits too.** A track's embedded cover is a `~COVER` field holding its image's hash (`~` can't be in a Vorbis comment's name, so no file's own tag clashes with it), so a new cover (from `update album info`) is an edit like any other: kept in the library and shown at once, written to the files if that's on, revertible, and expiring by the same rules. Its images are kept in `library.db`, out of backups (BAK-2): the new cover, and, once written, the file's own old front cover for a revert (that one with its format as the file named it, even if groovist can't show it); an image no edit names is deleted. After a restore, a cover edit not yet written has lost its image and is dropped; a written one is in the file. Writing replaces the file's front cover, wherever it is (a FLAC file's picture blocks, comments or ID3v2 tag; an MP4 file's first picture, as its pictures have no types; the rest stay); a revert puts the old one back, or takes the new one away if the file had none. A file whose tags can't hold a picture (a WAV with only RIFF INFO tags) isn't written. In details, `cover` reads "a picture" and can only be reverted.
- Each tag row in the details view shows where its value comes from: file, library, or both. `revert` drops the library value; for written changes it writes the old values back first.
- **How it works.** An edit is a `userdata.db` row against the track's `track_ref`, with the file's value when it was made. `library.tag` holds the values in effect, so grouping, lists, search and ReplayGain all see the edits; the file's own values for an edited field wait in `library.file_tag` for a revert. Every regroup lays the edits over the scan, so a rescan of a changed file, a restore and an import all keep them. Saving the value the track shows without an edit (the file's, or one worked out from the path) drops the edit.
- **The details' tag rows** (provisional, 2026-12-23, not yet confirmed with the user). The common fields are always listed, so a missing one can be filled in: title, artist, album, album artist, track number, disc number, date, genre; then every other field by its tag name. MusicBrainz IDs and ReplayGain values have their own groups. Only a value not from the file is marked: “· edited”, or “· from the file's path” for one worked out from the path (LIB-16). A value shows at most three lines. A tap opens the editor: the field's name, a line field, the file's value under it when edited (“in the file: …”, or “not in the file”), then `save`, `revert` (when edited) and `cancel`.
- **Several values** (provisional). For fields that commonly hold several (artist, album artist, genre, composer, lyricist, performer, conductor, arranger, producer), or any field holding more than one, the line field shows them separated by “; ” and saving splits there. Any other field is one value, kept whole: a semicolon or line breaks in a comment or lyrics survive, and a value with line breaks gets an editor of up to eight lines.
- **An album's details** (provisional) list its fields across its tracks: the shared value, or “N different values”; saving sets every track to the new value (MET-1), and `revert` drops the album's edits of that field. Blank, `save` does nothing when the tracks differ (it would wipe every track's value). The album keeps its id, and the playlist entries and queued blocks that stored the album take its new identity, so they keep finding it rather than leaning on the anchor track alone.
- **Not yet:** adding a field the track doesn't have and isn't one of the common ones.

## Playback and queue

The queue is a list of blocks, each played through in order, and playback decodes every file at its full resolution in the Rust core.

### The block queue

A block is one of four things: an album, a playlist, a shuffle mix, or a single song put in from search. A song alone plays with track gain, shows in the queue screen as its title, artist and “song”, and is saved by its `track_ref` (found again by path, then content hash). When a block finishes, it leaves the queue and the next one starts.

| Action | What happens to the queue |
| --- | --- |
| Tap an album, its art or a track | The current block is replaced by that album, starting at the tapped track. The rest of the queue stays. |
| `play next` | The album or playlist is inserted right after the current block. While a playlist plays, it goes right after the playing entry, and the rest of the playlist follows it. |
| `add to queue` | It is added at the end. |
| `play` on a playlist | Same as tapping an album: it replaces the current block. |
| `play` on a song in search | The song alone replaces the current block; `play next` and `add to queue` put it in alone too. |
| `shuffle songs` | The whole queue is replaced by one block: every track in the current view, shuffled. |
| `shuffle albums` | The whole queue is replaced by one block per album in the current view, in random order, each in track order. |

“Current view” means the list the shuffle was started from: the whole library, one artist, or one playlist. On an artist, `shuffle albums` plays only the artist's own albums, never a whole compilation it appears on, and `shuffle songs` plays every track of the artist's own albums plus the artist's own tracks from those compilations. The queue and position persist across app restarts, except a song shuffle, which lasts until the app closes; a restart goes on from the next queued album.

Several albums selected and played, put next or added go in as one block each, in selection order: `play` replaces the current block with the first and puts the rest right after it. Removing the playing block in the queue skips to the start of the next one.

`play next` during a playlist splits its block in two: the part up to and including the playing entry stays current, and the rest becomes a block of its own after what was put in, so the queue screen shows the playlist twice. The queue screen's own `play next` does the same. The playing part holds just its own entries, and the rest every other entry, including any added later. Both are saved by entry, so they come back after a restart and follow edits to the playlist: a removed entry leaves its part and a moved one stays in its part, so no entry plays in both parts or goes missing. If the playing entry is removed, playback goes on at the next entry after it that's still there, or, with none, at the next block; if only its playing song goes (a rescan), playback stays in the entry, as in an album. A known gap (the user's call, 2026-12-26, over tracking the playing entry through restarts): if the playing song is gone when the app starts again, playback resumes at its old place, which in a split playlist's playing part is a song already heard. As in any playing playlist, an entry already heard and moved to after the playing one plays again. The parts are blocks like any other: a tap replaces only the playing part, and removing it in the queue screen removes only it, so the rest of the playlist stays queued (the user's choice, 2026-12-26).

### Gapless and ReplayGain

- **Gapless** is always on. Encoder delay and padding are trimmed from MP3 (LAME header), AAC (the MP4 edit list, else iTunSMPB) and Opus (its pre-skip) files. The track after the one playing is always decoded ahead. A change of sample rate between tracks forces a new output stream: the engine holds the new track before its first frame, and reopens the stream at its rate once the last of the old track has been heard, so the gap is as short as the device allows.
- **ReplayGain** follows the block: album gain for album blocks and `shuffle albums`, track gain for `shuffle songs` and single-track playlist entries. The peak value prevents clipping. Modes: off, auto (the default, as above), track, album; plus a preamp from −12 to +12 dB in 1 dB steps. Each mode falls back on the other gain when a track lacks its own (most taggers write both; some only track gain). Gains come from `REPLAYGAIN_*` tags in every format, from any of a file’s tags (mp3gain writes an APE tag beside ID3v2), and Opus’s `R128_*` tags (moved +5 dB to ReplayGain’s level). The peak used is the track’s, else the album’s; with no peak at all a gain never raises the level, since the track may already reach full scale. A track with no gain plays as it is, without the preamp, which is there to balance tagged tracks against untagged ones. The gain is applied as audio is decoded, so a changed setting is heard once the buffered audio (up to 4 s) has played.

### Decoding and output

- **Formats in 1.0:** FLAC, WAV, AIFF, ALAC, MP3, AAC, Ogg Vorbis and Opus. FLAC and WAV are the priority and are tested up to 32-bit and 384 kHz.
- **Decoders** run in the Rust core, all of them Rust: symphonia for FLAC, WAV, AIFF, ALAC, MP3 and Vorbis, ruopus for Opus, rusty_aac for AAC (HE-AAC included), all in tonearm. No FFmpeg. The same decoders run on every phone, so behaviour doesn’t depend on the phone maker’s codecs.
- **Output** goes to Android at the file’s own sample rate, in 32-bit float, so nothing in the app reduces precision of files up to 24-bit; a 32-bit integer file keeps 24 bits (float’s mantissa). A rate the device refuses is resampled in the app. Android may still mix and resample to the device’s rate; the signal path line says so.
- **The engine** sits behind a Media3 `MediaLibraryService` with a custom player, so the notification, lock screen, Bluetooth controls and Android Auto all drive the same queue.

### Signal path

While something plays, the details view and now playing show each stage: the file’s format, the decoded format, whether Android resamples or mixes it, and the output device (phone speaker, wired, Bluetooth with its codec where Android reports it, or a USB DAC with its rate). The app reports what Android tells it and doesn’t guess.

What each stage rests on (2026-12-21):
- **decoded**: the decoder's rate and channels, always 32-bit float.
- **groovist**: resampled only if the stream Android granted runs at another rate than the file's (the device refused it).
- **android**: "mixed" when AAudio granted a shared stream (exclusive streams skip the mixer). The rate after it is known only where Android reports one: the primary output's mixer rate (`PROPERTY_OUTPUT_SAMPLE_RATE`) for the speaker and wired outputs, or a device whose reported rates exclude the stream's (or list one other). Otherwise "rate unknown".
- **output**: the device AAudio routed to, by kind, with its product name for USB (without Android's "USB-Audio - " prefix) and Bluetooth. The Bluetooth codec needs a runtime permission (`BLUETOOTH_CONNECT`) and isn't shown yet. Some phones (a Pixel 8 Pro) move a running stream to a newly plugged device without telling the app, so it kept reporting the old one. So when an output that can carry music is plugged in or out, half a second later the stream reopens if it isn't on the device Android routes music to (Android 13+; on 12, if a new device isn't the stream's, or the stream's device went). Phones that do report the change have already reopened it by then, and other outputs (screen recording, calls) don't interrupt playback.

The stages appear once the track is heard (before that the stream may still be about to reopen at the track's rate).

### Later

Bit-perfect USB output (Android 14’s preferred mixer attributes), DSD pass-through or conversion, and MQA pass-through are on the roadmap after 1.0. Bit-perfect mode will turn off app volume, ReplayGain and the equalizer while it is on, and the setting will say so.

## Online features

Every online feature is off until the user turns it on, and even then a request goes out only when the user acts on one album or artist. Any request reveals the phone’s IP address and the album or artist looked up, so the app keeps requests rare, direct and visible.

### Rules

- **Off by default.** Settings → online has a master switch and one switch per feature, each with one line on what it sends and to whom.
- **Only on an action.** Opening an artist’s `about`, running `update album info`, starting `update all album info`, or showing lyrics (for the song playing). The app never crawls the library on its own, because that would amount to uploading the library list; `update all album info` sends the albums with gaps, and only when the user starts it and has said so on its screen (the user's request, PRV-3).
- **Straight to the source.** Requests go to open services (MetaBrainz and Wikimedia, both non-profits, and LRCLIB, a free, open-source lyrics database) with no account, key or identifier. The only header beyond the defaults is the User-Agent MusicBrainz requires, naming the app, its version and its project page. Each feature may ask only its own hosts; a redirect is followed only to one of them (the Cover Art Archive's images live at the Internet Archive, `archive.org` and its servers), and every hop is logged.
- **Rust decides, Android fetches.** The core checks every rule (the switches, the hosts, MusicBrainz's one request a second, redirects, the cache, the log) and hands Kotlin one checked URL at a time; Kotlin fetches it with the platform's own HTTP, TLS and certificates, follows no redirect and returns the answer. Any failure there is "no answer". The offline flavour (PRV-8) has no fetcher, so it can't ask at all, and settings show no online section. It also asks for no network permission: its manifest drops the ACCESS_NETWORK_STATE that media3-common declares (only ExoPlayer, which groovist doesn't ship, uses it), so its permissions are the playback foreground service alone.
- **Cached.** Answers are kept in `library.db` until the user taps `search again`, so each item is looked up once. A busy answer from MusicBrainz (503: its limits, or its search overloaded) is asked again up to four times, after 1, 2, 4 and 8 seconds.
- **Visible.** Settings → online → request log lists every request the app has made: time, host, what it asked for and the answer (the last 1,000). It lives in `library.db`, which isn't backed up, so it never leaves the phone. (Provisional: in settings → online until the about page is built, last.)
- **MusicBrainz server.** Album lookups and artist info go to musicbrainz.org, one request a second as it asks, or, if the user picks it in settings › online, to VideoLAN's mirror of it (mb.videolan.org, the same web service, kept up to date by VideoLAN), at four a second: it states no limit, and four is polite. Only the server picked is asked, redirects included, and settings name it as where the artist and title go. Answers are kept per server, so switching asks again.
- **Routable.** An optional proxy setting (`socks://host:port` or `http://host:port`) sends every request through Orbot or another local proxy; with SOCKS the proxy looks the host up too.

### Features

| Feature | Source | What it sends |
| --- | --- | --- |
| Album lookups | MusicBrainz search and release lookups | Album artist, album title, then a release ID |
| Cover art | Cover Art Archive, whose images the Internet Archive serves | A MusicBrainz release ID |
| Artist info | MusicBrainz artist (from the server picked), then Wikidata, then the Wikipedia summary | The artist's MusicBrainz ID, or its name and an album title; then a Wikidata ID and an article title |
| Artist images | Wikimedia Commons (the Wikidata image) | A file name |
| Lyrics | LRCLIB (lrclib.net), a free, open-source lyrics database | The song's title, artist, album and length in seconds |

The bio shows its source and CC BY-SA licence. Artist images show their Commons credit.

### Update album info

`update album info`, on the album page with album lookups on (MET-6, MET-7):

- **Search** MusicBrainz by the album's artist and title (only those two); while no release is sure, again by its tracks' most common artist if that's another (an album artist tag can be wrong: "Dopamine" by "Dopamine"), then by the title alone. Releases with the album's track count are looked up in MusicBrainz's order, up to eight in all over every search, until one fits on both titles and lengths (and the release the album is already tagged with, wherever it is). A release is sure, if it's by the album's artist or its tracks' (a release the title alone found by someone else never is), when every track title matches the files' (a track with no title tag goes by its file name, less a leading track number, as the library shows it; letters and digits only, the word "version" aside, a slip of one letter in five allowed: "Reckless Abadon" is "Reckless Abandon"), or every length is within two seconds. Those looked up come first: sure ones, then the most titles matched, then the closest lengths. Each candidate shows its artist, date, country, format, track count and, if looked up, how many titles match and how close its lengths are. (Titles tell apart editions that differ only in bonus tracks, and lengths can't find a file with a hidden track the release counts differently.)
- **Preview** the one tapped: every album-wide field it sets, now and after, and each track's title and artist, now and after. Tracks pair in path order, in disc and track order if every track has its own pair of numbers, by title (each release track takes the file with its title, the rest filling in), or by length (closest lengths first, for files whose titles and numbers are both wrong; only when that makes every length fit and no other order does), whichever fits the release best (titles, then lengths), since numbers and names can disagree with the release; a release with a different track count can't be applied. With cover art on, the release's front cover from the Cover Art Archive shows above, used unless tapped off.
- **Search again** asks MusicBrainz again, and forgets the kept answers for every release listed and its cover, so whatever is opened next is fresh too.
- **Apply** sets, on every track: album, album artist and its sort name, date, original date, release type, compilation (Various Artists releases), and the MusicBrainz release, release group and album artist IDs; per track: title, artist and its sort name, track and disc numbers (disc only for a release of more than one), and the MusicBrainz recording, track and artist IDs. All are tag edits, made together, all or none, and revertible like any edit; with writing on, each file is written once with all of them, so a file whose values came from its path gets every tag that says what it is; playlists and the queue follow the album. If the album's tracks changed since the preview, nothing is applied and the screen says so.

### Update all album info

`update all album info`, in settings › online with album lookups on (MET-6), runs `update album info` over the library in the background (it goes on if the screen closes; a foreground service keeps the app running meanwhile, with a notification showing “updating album info · 12 of 340 albums” and a progress bar, gone when the run ends: the user's call, 2026-12-24. Android 13 and later ask for the notification permission when the first run starts, and the run goes on without the notification if it's refused. Only the standard flavour has the service and its permissions):

- **Which albums:** those with a title where some track lacks, from its tags (a value from its path doesn't count), its MusicBrainz album ID, album artist, date, track number or cover.
- **Each album** is searched and compared as `update album info` does; the best release is the first of those looked up (the one it's already tagged with, if that's as good), else the first with as many tracks. "Sure" is as above: every title matches, or every length is within two seconds.
- **Review:** the screen shows progress (`looking up albums: 12 of 140`) and the list: matches, the sure ones checked and the rest not (tap to change), then albums with no match. Albums MusicBrainz couldn't be asked about are counted; looking up again redoes them, the rest come from kept answers.
- **Apply** fixes the checked albums one by one, each with the release's front cover if it has one; an album whose cover can't be had now (Android cuts the network of an app in the background) isn't applied and stays listed, to apply again (the user's choice: every match's cover replaces the album's), written to the files if that's on; applied ones leave the list.

### Artist info

An artist's `about`, with artist info on (ONL-5, OSS-3; provisional, 2026-12-24), asks when the page is first shown, once, and keeps the answers until `search again`:

- **Which artist:** the MusicBrainz artist ID most of its albums carry (`update album info` writes it), counting only albums it alone is the album artist of; else a MusicBrainz search for its newest album by title and its name, taking the artist credited on a release group of that title, so a common name can't find someone else. MusicBrainz knowing neither: "MusicBrainz doesn't know this artist".
- **Then** the artist with its links from MusicBrainz, its Wikidata item (Wikipedia article, image, official website), the Wikipedia summary in the phone's language (English if there's no article in it), and, with artist photos on (a switch of its own, under artist info), the Commons image's 640 px thumbnail and its author and licence. Commons' tracking parameters are taken off the thumbnail's address. Only MusicBrainz failing fails the page; the bio, photo and links each come if they can.
- **Shown:** the library facts, then the photo with “photo: author · licence” under it (a tap opens its Commons page), the summary with “from Wikipedia · CC BY-SA 4.0 · tap to read the article”, the links, and `search again`.

### Official links

Links come from MusicBrainz artist URL relationships (official homepage, Bandcamp, ticketing; ended ones left out) and Wikidata’s official website, each once, as `official site`, `Bandcamp` and `tour dates` (the ticketing link). Not “purchase for mail-order”: it names any shop that sells the records by post (CDJapan for many artists), not the artist's own, and nothing tells them apart (the user's report, 2026-12-24); the official site and Bandcamp lead to the artist's own store. Every link row shows its domain. A built-in blocklist drops known ticket resellers and marketplaces (Amazon, eBay, Discogs, StubHub, Viagogo and others, matched on any part of the host), because the data is community-edited. Links open in the user’s browser.

### Tour dates

There is no open source for tour dates that meets the rules: Bandsintown’s API is for artists’ own sites and sends ticket buyers through tracking redirects, and Songkick licenses its API for a fee. So `tour dates` is a link: the MusicBrainz ticketing link, shown only when there is one (the homepage again added nothing: the user's report, 2026-12-24). MusicBrainz's own events are entered after the fact: none of three artists checked on 2026-12-24 had an upcoming one.

## System surfaces

Outside the app the system draws everything, so the aim there is to carry the app’s information and its block queue, not its look. As in podist, the app controls content and icons, never layout or fonts.

| Surface | What the app controls |
| --- | --- |
| Media notification and lock screen | Track title, album · artist, full-resolution artwork, previous · play/pause · next, and a custom `next album` command |
| Android Auto | The browse tree, titles and subtitles, artwork, grid or list style per level, search results, custom commands |
| Bluetooth and headset buttons | Previous, play/pause and next through the media session |
| Launcher icon | A record seen from above on black: grey rim, white label ring and curve, light grey tonearm. Unchanged by the accent; a white-only version for themed icons and the notification |

### Android Auto

The car plays the same queue with the same rules; the phone and the car never disagree about what’s next.

- **Root tabs:** `albums`, `artists`, `playlists`, `queue`.
- **albums** is a grid in chronological order. Each album is both playable (plays the whole album, replacing the current block) and browsable (opens its tracks; a track plays the album from there).
- **artists** is a list with “N albums” subtitles; an artist opens their albums as a grid.
- **playlists** lists playlists, each playable and browsable. A playlist opens its entries (albums and songs, missing files left out); an entry plays the playlist from there, as on the phone.
- **queue** lists the queue's blocks as the queue screen labels them; tapping one skips to its start (provisional, 2026-12-23).
- **Subtitles** read “artist · 1973” for albums. Long names are cut on grapheme boundaries.
- **Custom commands** on the playback screen: `shuffle albums` and `shuffle songs`, and `next album`. The car's playback screen has no current view, so its shuffles are the whole library's (provisional, 2026-12-23).
- **Search** always answers: it searches albums, then artists, then tracks in the library, and returns an empty result rather than nothing.
- **Voice** (“play X on groovist”, in the car or from the phone's Assistant) plays what Rust picks: an album titled X, else the artist named X (their albums shuffled), else an album whose title starts with X's words, else the best artist, else the best album (artist and title words together), else the best song's album from that song. Nothing matching plays nothing, leaving the queue as it was; with no X, the library's albums shuffled (provisional, 2026-12-23).
- **Who may connect** (provisional, 2026-12-23): the app and its notification may do everything; Android Auto and trusted system controllers (lock screen, Bluetooth) may browse, play, `next album` and shuffle; any other app only play, pause and skip, without reading the library or changing the queue. The shuffle buttons are the car's only: the phone's notification keeps previous, play/pause, next and `next album` (SYS-1).
- **Fresh lists.** The car is told when the queue changes and when a scan regroups the library, so it never shows blocks that are gone.
- **Artwork** reaches the car through a content provider serving the cover thumbnails, read only and only to the browser it was granted to. Names longer than 30 characters are cut before the year, so the year always shows.
- **Legacy fallback.** The car can ask for an item by media ID alone, so items are always rebuilt from the library, never from a cache that might lack titles.

Test with the Desktop Head Unit, and take screenshots only in it: podist found its lower-area tap coordinates don’t match screenshots.

## Decisions

Each decision is recorded with its reason, so later rounds don’t reopen it without new information.

| Decision | Reason |
| --- | --- |
| No companion desktop app | MusicBrainz Picard already does desktop tagging well; a second app adds a sync problem |
| Files are the truth; edits go to the library first | Non-destructive, and works on read-only storage |
| Writing to files is a user setting, off by default | Writing changes the user’s files; the user decides |
| Settings is a cog at the bottom left of the library; `search` and the shuffles' `⋮` at the bottom right | The user's calls: in the first design round, a `settings` action across the foot of every page looked plastered on; on 2026-12-23, search and `⋮` moved from the top to the foot, within the thumb's reach |
| The artist page has no artist image | The user's call in design round 3: the album covers under it are the bigger, better picture |
| The albums sort shows only the current sort, on the right: its name cycles, its arrow flips | The user's call in the first design round: all three options at once looked odd |
| Library only from folders the user picks | Predictable scope, no surprise podcasts or voice notes, no media index quirks |
| No assumed folder layout; albums group by tags | Users organise music many ways; the user gives folders and the app does the traversal |
| Search is a button, not a pull-down gesture | The user’s choice |
| Theme copied from podist, then groovist’s own | The app will differ enough that a shared library would only constrain both |
| Shared audio crates in their own repository, as a git dependency | One engine for both apps; crates.io publishing can come later |
| Covers fall back to an image named after the album, then the folder's only image, then an outlined title placeholder | The user's choice: common in real libraries (Kintsugi.JPG); a placeholder with the title still tells albums apart |
| Images are decoded and thumbnailed in the Rust core | The user's choice: online cover lookups will be in the core too (as podist's HTTP is), so all artwork lives in one place |
| A track with no album tag is a single | The user's choice: offline, nothing better identifies it; an online lookup can later |
| Files with no album and no artist are hidden by default, shown on request as one unknown album | The user's choice (2026-12-21): message attachments and voice notes on their phone cluttered the grid as one-track albums |
| Files with no tags take title, artist and album from their path and name | The user's choice (2026-12-21): “we can't rely solely on tags”; their Bandcamp WAVs carry none. Bends “no assumed folder layout” for untagged files only: tagged files are never read by path |
| Featured artists don't change an album's artist | The user's choice: they're shown per track |
| A folder inside a picked folder is refused, with the reason | The user's choice: picking one is likely confusion over missing tracks, which the message answers |
| Kotlin lists and opens files; Rust decides what to read and reads it from a file descriptor | Measured: the provider's calls dominate and parallelise; Rust↔Kotlin calls are too cheap to matter. The user's choice after the check |
| Tracks keyed by relative path plus a content hash | Folder permissions are not restored from a backup, so URIs can’t be keys |
| Sort by original release date | A remaster otherwise lands in the wrong decade |
| Queue of blocks; tapping an album replaces only the current block | The user’s rule: the rest of the queue is kept |
| Both shuffles act on the current view and replace the whole queue | The user’s choice: a shuffle starts a new session |
| Several albums selected go in as one block each; removing the playing block skips to the next | The user’s choice (2026-12-22): each album leaves the queue when it finishes, as any album does |
| An artist's shuffles: its own albums, plus its own tracks from compilations for `shuffle songs` | The user’s choice (2026-12-22): a shuffle on an artist shouldn't play other artists' songs |
| Fine scrubbing slows as the finger slides down from the seek bar | The user’s choice (2026-12-22) over a zoomed strip or nudge buttons |
| Playlists mix whole albums and single tracks | The user’s choice; album entries follow later fixes |
| Playlists stored in the app, protected by backup and export | The user’s choice; no M3U files in the music folders |
| Offline by default, online features opt-in and per action | No data collection; a library crawl would leak the library |
| Tour dates as a link, not a feed | No open tour-date source meets the privacy and official-link rules |
| Artist album counts in grey, not the accent | The accent marks things to act on; a total isn’t one |
| A 19 sp list head for the sort; the shuffles in `⋮` (the user's choice, 2026-12-22: the list head was crowded; at the library's foot since 2026-12-23) | Long lists put bottom actions out of reach; it follows podist’s `select all` line |
| Staggered two-column album grid with reflections | Requested look; gives depth without shadows or cards |
| Covers in the grid and lists get an edge light and bevel instead of a reflection; reflections stay on the album page and now playing | The user’s choice (2026-12-21) after trying reflection, bevel, scroll parallax, press tilt alone, a gyroscope lean, a light that followed the phone, and combinations on their phone: the reflection didn’t come across at grid size, and the gyroscope effects weren’t worth including |
| Rust decoders for every format: symphonia, ruopus for Opus, rusty_aac for AAC; no FFmpeg | The user's choice (2026-12-21), after a bake-off against libopus and ffmpeg: both within float rounding of the references and hundreds of times faster than real time, where building FFmpeg for two codecs would weigh far more |
| Output in 32-bit float only, not 32-bit integer | Float carries every 24-bit file exactly, and AAudio mixes in float anyway; 32-bit integer files (rare) keep 24 bits |
| The player opens files by the document ID the scanner saw | A provider's IDs needn't follow paths; Kotlin opens the file and hands Rust the descriptor |
| Album and artist pages may take their accent from the artwork (BRW-13), an exception to "one accent" | The user's choice (2026-12-21): the art is what those pages are about; elsewhere the user's accent stays. Stretch goal for M3; the color must still read on black. Built 2026-12-22 as a setting, off by default: the cover's most prominent vivid hue (32 px, greys and near-black skipped, at least 5% of it), brightened to 4.5:1 on black; none, and the page keeps the user's accent. An artist page uses its newest album's cover, so the sort doesn't change it |
| 32-bit FLAC unsupported for now (PLY-2) | The user's choice (2026-12-22): symphonia can't decode it, none are in the library; such a file is reported as damaged and skipped |
| No Bluetooth codec in the signal path for 1.0; root/adb diagnostics (LTR-8) a stretch goal after it | The user's choice (2026-12-22): Android exposes the codec only to system apps, so the `BLUETOOTH_CONNECT` permission wouldn't help; `dumpsys` output is unstable across versions and makers |
| A song shuffle isn't restored after a restart (PLY-11) | The user's choice (2026-12-22): a shuffle can be ephemeral. Saving its order cost a 50,000-track list in the backup and broke on re-tags and duplicate files |
| `next album` in the app sits in a `⋮` menu at the top right of now playing (QUE-9) | The user's choice (2026-12-22), over a text action at the foot, a long press on forward, or a fourth ring |
| Now playing has a header bar: `⌄` (shrink to the mini player) at the left, `⋮` and later cast at the right; the mini player and now playing are one sheet, the cover flying between them | The user's choice (2026-12-22), after YouTube Music: a button so a swipe isn't the only way back, and a transition that keeps the two in context. Header over a footer bar. Cast is not decided: Google Cast needs Play services, which the free-software rule excludes |
| The waveform's toggle is in now playing's `⋮` menu, and the choice is kept (PLY-13) | The user's choice (2026-12-22), over a long press on the seek bar or a button by the times |
| The queue is a pivot page inside the now playing sheet (`now playing · queue`), not a screen of its own (QUE-8) | The user's choice (2026-12-22): it should feel part of the player; headers over a headerless swipe or a list sliding up over the art. Later views don't share it: lyrics replace the art, and artist info stays on the artist page |
| Lyrics are in 1.0 (PLY-14): the file's own, else LRCLIB's | The user's choice (2026-12-25), moving lyrics out of the post-1.0 list. LRCLIB is the one open source for them: free, with no key or account, MIT-licensed server code, and synced lyrics. It adds lrclib.net to PRV-5's hosts, behind a `lyrics` switch of its own as every online feature has (ONL-1) |
| LRCLIB is asked when lyrics are shown, one song at a time, and its answers cached, never written to the files | The user's choice (2026-12-25), over fetching every track's lyrics during `update album info` and `update all album info`: about 0.2 s a song is fast enough on demand, and a first `update all` would have taken hours at LRCLIB's rate limit (about 90 requests a minute) |
| Lyrics replace the art, toggled from `⋮`; synced lines follow the song but don't seek | The user's choices (2026-12-25), over a third pivot page and tap-to-seek |
| `play next` during a playlist goes after the playing entry, not after the whole playlist (2026-12-26) | The user's bug report: an album put next while a playlist plays should come after the playlist's current album. The playlist's block is split there; each part holds a set of entries, so edits never play one twice or lose one |
| DSD, MQA and bit-perfect after 1.0 | The user’s FLAC and WAV library doesn’t need them yet |
| A song from search can be queued alone: a fourth block kind, played with track gain (2026-12-23) | The user's choice, over acting on its album; search's song menu offers `play`, `play next` and `add to queue` on the song itself |
| Kotlin fetches with the platform's HTTP; every online rule is in Rust (2026-12-23) | The user's choice: TLS and certificates get the phone's security updates, proxies come built in, and no crypto crates go into the Rust build |
| The Internet Archive's hosts are allowed, for Cover Art Archive images only (PRV-5, 2026-12-23) | The user's choice: the Cover Art Archive serves its images from there, through redirects |
| A fetched cover is a tag edit: shown at once, embedded in the files if writing is on, revertible (2026-12-23) | The user's choice, over library-only covers or a cover.jpg beside the files |
| `update all album info` in settings: albums with gaps looked up in the background into a review list, the one batch lookup PRV-3 allows, started by the user, sure matches checked, every applied match with its release's cover (2026-12-23) | The user's request and choices; `update album info` alone is too slow for a whole library |
| VideoLAN's MusicBrainz mirror (mb.videolan.org) as an optional server for album lookups, at four requests a second (PRV-5, 2026-12-23) | The user's call: MusicBrainz's one a second, and its overloaded search, make `update all album info` slow; the mirror answered every request in about 0.6 s. Off by default; it isn't advertised as a public service, so it stays a choice |
| `update album info` and `update all album info`, not “fix” (2026-12-23) | The user's call: it never touches the audio, only the info about it, and most people don't know “tags” or “metadata”, so the labels say album info |
| No related or similar artists on the `about` page (ONL-6 dropped, 2026-12-24) | The user's choice: the bio, photo and official links were wanted; the related lists came from the web-chat draft |
| An artist is found by its tagged MusicBrainz ID, else through one of its albums (provisional, 2026-12-24) | A name search alone finds the wrong artist for common names; the album search credits the right one, and `update album info` writes the ID for next time |
| A written edit can be reverted for a limited time (30 days, provisional): revert writes the old values back; after that the file's values stand (MET-4, MET-5) (2026-12-23) | The user's choice: reverting a write, such as a wrong cover, matters soon after it, not forever. The old text values are the edit's stored original; a written cover's old image will be kept for the same window. The safety copy for the re-read check is temporary (the whole file, deleted after each write), also the user's choice |

## Sources

- [MusicBrainz artist–URL relationship types](https://musicbrainz.org/relationships/artist-url)
- [MusicBrainz API rate limiting](https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting)
- [ListenBrainz similar-artist data](https://community.metabrainz.org/t/how-does-similar-artists-work/678642)
- [Bandsintown API documentation](https://artists.bandsintown.com/support/public-api)
- [Songkick data access (JamBase comparison)](https://data.jambase.com/compare/songkick)
- [Android Auto Backup](https://developer.android.com/identity/data/autobackup)
- [Android preferred mixer attributes on USB devices](https://source.android.com/docs/core/audio/preferred-mixer-attr)
- [Android high-resolution audio](https://source.android.com/docs/core/audio/highres-effects)
