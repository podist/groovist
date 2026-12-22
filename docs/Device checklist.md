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
- [ ] An album that changes sample rate (e.g. 44.1 to 96 kHz) has only a short gap at the change (PLY-4).
- [ ] AAC (`.m4a`) and Opus files play.

ReplayGain and the equalizer:
- [ ] Tracks with ReplayGain tags play at an even level; `off` makes the difference heard (PLY-6).
- [ ] Settings → playback → equalizer opens the phone's equalizer, and its changes are heard (PLY-7).

Signal path (album page → format line, while a track of the album plays; DET-4, DET-5):
- [ ] Phone speaker: output "phone speaker", Android's rate as the phone's mixer rate.
- [ ] Wired headphones (USB-C adapter): output "usb audio" with the adapter's name.
- [ ] Bluetooth: output "bluetooth" with the headphones' name; rate unknown.
- [ ] Studio 24c with a 96 kHz file: output "usb audio · Studio 24c"; what Android says about the rate.
- [ ] Plugging or unplugging an output while the details are open updates the signal path.
