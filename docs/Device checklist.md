# Device checklist

What the emulator can't check, for the user to run on a physical phone (Pixel 8 Pro),
the PreSonus Studio 24c and the car. Each line names the roadmap item it closes. Tick it
with the date and what was seen; anything that fails goes back to Claude.

## M1 Library and browsing

- [ ] TalkBack reads every M1 screen: each button and row says what it is (ACC-1).
- [x] Scrolling the albums grid and the artists list stays smooth, fast flings included (PRF-1).
- [ ] A first scan and a rescan of the user's library take about as long as on the emulator (PRF-2).
- [x] The grid look (edge light, bevel) is signed off in daylight.

## M2 Playback engine

`scripts/test-album.sh` makes two albums in `build/test-albums` for the open lines: a
continuous chord across a 44.1 → 96 → 44.1 kHz change, AAC and Opus, and two ReplayGain-tagged
tracks 20 dB apart. Its header says what to listen for.

Signed off by the user 2026-12-22 as ticked. The open lines are carried to M3: they are
easier to judge with the now playing view, which will show the playing format and rate.

Playback and controls:

- [x] Play, skip and seek respond at once (2026-12-21).
- [x] The lock screen shows the cover, title and artist, and its controls work (PLY-8, SYS-1).
- [ ] A phone call pauses, and playback can be resumed after it (PLY-10).
- [x] Bluetooth headphones' or the car's play, pause and skip buttons work (PLY-8).
- [x] Unplugging wired headphones or turning Bluetooth off pauses (PLY-10).

Gapless and rates:

- [x] A live album or continuous mix crosses its track boundaries with no click or gap (PLY-5).
- [x] An album that changes sample rate (e.g. 44.1 to 96 kHz) has only a short gap at the change (PLY-4).
- [x] AAC (`.m4a`) and Opus files play.

ReplayGain and the equalizer:

- [x] Tracks with ReplayGain tags play at an even level; `off` makes the difference heard (PLY-6).
  Checked in detail by the ReplayGain test plan below.
- [x] Settings → playback → equalizer opens the phone's equalizer, and its changes are heard (PLY-7).

Signal path (album page → format line, while a track of the album plays; DET-4, DET-5):
- [x] Phone speaker: output "phone speaker", Android's rate as the phone's mixer rate.
- [x] Wired headphones (USB-C adapter): output "usb audio" with the adapter's name.
- [x] Bluetooth: output "bluetooth" with the headphones' name; rate unknown. Signed off by the user 2026-12-26.
- [x] Studio 24c with a 96 kHz file: output "usb audio · Studio 24c"; what Android says about the rate. Signed off by the user 2026-12-26.
- [x] Plugging or unplugging an output while the details are open updates the signal path.

## M4 Playlists, backup and restore

- [ ] With the real library: make a playlist from albums (select, `add to playlist`) and tracks (long press on an album page), play it, tap an entry, shuffle both ways, move entries and remove some (PLS-1 to PLS-4, QUE-4 to QUE-6).
- [ ] A playlist entry whose file is moved away shows “file not found” and stays until removed; moved back and rescanned, it plays again (PLS-4).
- [ ] Settings → library → `export library data` to a file on the phone; then Android settings → apps → groovist → storage → clear storage; pick the music folder again; `import library data` from the file: the playlists, ReplayGain mode and accent come back, and the report finds every entry (BAK-6).
- [ ] `ANDROID_SERIAL=<phone> scripts/test-backup.sh` with the phone on USB (BAK-7), then open groovist: it asks for the folders again, and after `done` the report finds every entry (BAK-4, BAK-5).

## M5 Android Auto

The emulator has no Google Play services, so Android Auto and the Desktop Head Unit run only
with the phone: Android Auto's developer settings › start head unit server, then
`adb forward tcp:5277 tcp:5277` and `~/Library/Android/sdk/extras/google/auto/desktop-head-unit`.
Screenshots only in the DHU.

- [x] Settings › android auto › set up: the steps match the phone's screens, and `open android auto settings` opens Android Auto (AUT-9). Afterwards groovist is listed in the car.
- [x] The root shows `albums`, `artists`, `playlists`, `queue`; albums are a grid with covers and “artist · year” (AUT-2, AUT-3, AUT-5).
- [x] An album opens to `play`, `play next`, `add to queue`, then its tracks; each row does what it says, and a track plays the album from there (AUT-3, AUT-4). Signed off by the user 2026-12-27 (hours of use).
- [x] Albums without a cover show their title in an outlined square, in the grid and on the playback screen. Signed off by the user 2026-12-27 (hours of use).
- [x] Artists show “N albums” and open a grid of their albums (AUT-5).
- [x] A playlist opens to `play`, `play next`, `add to queue`, `shuffle albums`, `shuffle songs`, then its entries; an entry plays the playlist from there (AUT-4). Signed off by the user 2026-12-27 (hours of use).
- [x] `queue` lists the phone's queue; a block skips there; the phone agrees (AUT-4).
- [x] The playback screen offers `next album`; `albums` and each artist start with `shuffle albums` and `shuffle songs` rows, and each does what it says (AUT-6). Signed off by the user 2026-12-27 (hours of use).
- [x] Search by text finds albums, then artists, then songs; nonsense shows an empty list rather than spinning (AUT-7).
- [x] A song picked from search plays, and Android Auto doesn't crash. Signed off by the user 2026-12-27 (hours of use).
- [x] “Play <album> on groovist” plays it; “play <artist> on groovist” shuffles their albums (AUT-7, provisional).
- [x] After a phone restart, the car shows titles and covers straight away (AUT-8). Signed off by the user 2026-12-26.
- [x] A week of drives: no titles missing, no disagreement between car and phone about what's next. Signed off by the user 2026-12-26.

## M6 Metadata tools

Use a copy of an album, or one you don't mind changing: these write to the files.

- [ ] Settings › library › write changes to files: the folder picker opens on each music folder in turn; after `use this folder` and `allow` on each, the row says it's on (MET-3).
- [ ] With it on, an album's genre edited in its details shows in another music app (or a file manager's details) after it rescans; the track's details say “edited, in the file too”.
- [ ] `revert` takes it out of the file again, also after turning writing off.
- [ ] A folder on an SD card, if you have one, writes the same way.
- [ ] Settings › library health lists your library's issues with counts; an issue opens its albums, and an album opens its page. If it finds albums split by album artist or discs split across folders, `merge` makes each set one album (HLT-1, HLT-2).
- [ ] Settings › online: off by default, and while it's off nothing goes out (PRV-2). Turn it on, then album lookups and cover art.
- [ ] On an album you know, `update album info` lists releases, the right one near the top with "lengths within" a second or two; tapping it shows the changes and the cover; `apply` fixes the album (MET-6, MET-7, ONL-4).
- [ ] With writing on, the fixed album's tags and cover show in another app; reverting the cover in its details puts the old one back.
- [ ] Settings › online › request log lists every request, MusicBrainz at most one a second, and the cover's hops to archive.org (PRV-6).
- [ ] Try `update album info` on ten albums from your library and note how many match (target: 9 of 10).
- [ ] Settings › online › MusicBrainz server: switch to mb.videolan.org; `update all album info` runs several times faster, and the request log shows mb.videolan.org.
- [ ] Settings › online › `update all album info`: start it, leave the screen and come back (it goes on); review the list, untick one, apply; the fixed albums show their new tags and covers.
- [ ] `update all album info` with a large library: the first start asks to allow notifications; allow it. Go to the home screen: a notification shows “updating album info”, “N of M albums” and a filling bar; tapping it opens groovist. Tap `stop` (or let it finish) and the notification goes. Leave it running with the screen off for a few minutes: it keeps going. Start one and go back at once, then open `update all album info` again while it runs: the notification appears.
- [ ] If you use Orbot: proxy `socks://127.0.0.1:9050`, then a fix still works (PRV-7).

## M7 Artist info

- [ ] Settings › online: turn on `artist info` and `artist photos`. Open the `about` page of 20 of your artists. For each, every link shown (official site, Bandcamp, tour dates) goes to the artist's own site or an official store, never a reseller or marketplace. Note any that don't.
- [ ] The bio is about the right artist, in your phone's language when Wikipedia has it; the photo is of them, with its credit under it; tapping the credit and the "from Wikipedia" line opens the browser.
- [ ] Back in `artists`, those with no `artist.jpg` show their photo; turning `artist photos` off puts their covers back.
- [ ] With `artist info` off, an artist's `about` shows only the album count, years and length, and settings › online › request log gains nothing.

## Lyrics

- [ ] Settings › online › lyrics on. Play a song from your library with no lyrics of its own, open now playing, `⋮` › `show lyrics`: they appear within a second or so; synced ones follow the song, the current line white, and scrolling by hand lets you look ahead until the next line. Skip to the next song: its lyrics follow. A song with lyrics in its tags shows those, with nothing in the request log for it. `show cover` brings the art back, and the choice survives closing the app.

## Play next in a playlist

- [ ] Play a playlist with several entries. While its first entry plays, open an album and tap `play next`: the queue shows the playlist, then the album, then the playlist again with its remaining entries. Let the entry finish: the album plays, then the rest of the playlist. Close and reopen the app midway: the queue comes back the same.

## Fine scrubbing: zoom and sound

With the waveform shown (`⋮` › `show waveform`), headphones on, a track playing.

- [ ] Drag along the bar, then slide down: the waveform zooms in at half, quarter and fine, the play position stays in the middle, and it eases back out on letting go.
- [ ] While dragging, the music stops and you hear the passage under your finger at its normal pitch: recognisable at a slow drag, in pieces at a fast one, stepping back when dragging back, silent when your finger rests. No clicks, crackle or warble at a steady drag.
- [ ] Let go: it plays on from there.
- [ ] Paused, drag: silent, and other apps' audio isn't interrupted; let go: it stays paused at the new place.
- [ ] At fine speed, you can pick out a single note or word by ear.

## 1.0 accessibility

- [ ] With TalkBack on, every screen added since M1 (now playing, queue, playlists, details, settings and its pages, update album info, an artist's `about`, search, selection) reads each control as what it is, and each text field by its heading ("search, edit box"). The emulator has no TalkBack; its accessibility tree passed on 2026-12-24 (ACC-1). Listen for the " · " separators in captions (album tiles read "title, artist · year"): if TalkBack speaks them aloud, note where.

## ReplayGain test plan (PLY-6)

`scripts/test-album.sh` makes three albums, "groovist test: ReplayGain 1 to 3": the same
chord at different levels and tags, each track 8 s. Signed off by the user 2026-12-22: it works as intended. Every test is a level match: a test track
should sound exactly as loud as its reference. Every mistake would be 6 dB or more, which is
plain to hear (unlike "about right"). Each track's title says what it should match.
Settings → playback sets the mode and the preamp. A change is heard within about 4 s (the
buffered audio plays out first).

Until the block queue (M3), everything plays as an album, so `auto` behaves like `album`.

Album 1, modes (preamp 0): A reference, the test track, B reference.

- [x] `track`: the test track sounds as loud as A.
- [x] `album`: the test track sounds as loud as B (6 dB quieter than A).
- [x] `auto`: as `album`.
- [x] `off`: the test track is the loudest of the three.

Album 2, fallbacks and formats (preamp 0): a reference, then a FLAC with only an album gain,
a FLAC with only a track gain, an Opus with an R128 gain, and an MP3 with ID3 gains.

- [x] `track` and `album`: all five tracks sound equally loud.
- [x] `off`: the four test tracks are louder than the reference.

Album 3, peaks and preamp (mode `track` or `album`):
1. reference, untagged: never changes
2. tagged +12 dB with a peak of 0.5: allowed only +6 dB, or it would clip
3. tagged +6 dB with no peak: not raised at all
4. tagged −6 dB with a peak of 0.5: follows the preamp

| Preamp | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- |
| 0 dB | ref | = ref | = ref | = ref |
| +6 dB | ref | = ref | = ref | 6 dB louder |
| −6 dB | ref | = ref | = ref | 6 dB quieter |
| +12 dB | ref | = ref | = ref | 12 dB louder |
| `off` (any preamp) | ref | 6 dB quieter | = ref | 6 dB louder |

- [x] Every row of the table holds.
- [x] Changing the preamp while track 4 plays changes its level within about 4 s.

Album "groovist test: ReplayGain", real loudness (two tracks 20 dB apart, tagged from
measured loudness):

- [x] Any mode but `off`: both tracks sound equally loud. `off`: the second is far quieter.

groovist's own scanner and gain code give exactly these levels for these files (checked
2026-12-22). A mismatch on the phone is a bug in playback, not in the test files. One
consequence of the rules: Opus gains carry no peak, so the preamp never raises an Opus track
above 0 dB.

